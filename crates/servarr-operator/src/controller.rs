use std::str::FromStr;
use std::sync::Arc;

use anyhow::Result;
use futures::StreamExt;
use k8s_openapi::api::apps::v1::Deployment;
use k8s_openapi::api::core::v1::{ConfigMap, Secret, Service};
use k8s_openapi::api::networking::v1::NetworkPolicy;
use kube::api::{Api, DeleteParams, Patch, PatchParams, PostParams};
use kube::runtime::controller::{Action, Controller};
use kube::runtime::events::{Event, EventType, Recorder};
use kube::runtime::reflector::{self, ObjectRef};
use kube::runtime::watcher;
use kube::{Client, Resource, ResourceExt};
use servarr_api::AppKind;
use servarr_api::TenantSafeMessage;
use servarr_api::k8s::{kube_err_public_summary, kube_err_summary};
use servarr_crds::{
    AppConfig, AppDefaults, AppType, Condition, ServarrApp, ServarrAppStatus, condition_types,
};
use thiserror::Error;
use tokio::time::Duration;
use tracing::{debug, error, info, warn};

use crate::context::Context;
use crate::metrics::{
    increment_backup_operations, increment_drift_corrections, increment_event_publish_failure,
    increment_managed_apps_list_failure, increment_reconcile_total, observe_reconcile_duration,
    set_managed_apps,
};

mod cleanup;
mod cleanup_classify;
use cleanup::{cleanup_prowlarr_registration, cleanup_seerr_registration};
mod download_health;
use download_health::check_download_client_health;
use peer_blocklist::PeerCheck;
mod backup_pending;
mod backup_run;
mod backup_schedule;
pub(crate) use backup_schedule::normalize_backup_schedule;
mod admin_account;
mod backup_prune;
mod cleanuparr_bootstrap;
mod cleanuparr_downloads;
mod cleanuparr_settings;
mod cross_app;
mod download_loops;
mod health_throttle;
mod houndarr_adopt;
mod houndarr_bootstrap;
mod loop_analysis;
mod observation;
mod peer_blocklist;
mod prowlarr_sync;
mod pvc_apply;
mod rpc_auth;
mod rpc_password;
mod seerr_sync;
mod series_prune;
mod sync_steps;

mod servarr_access;
mod transmission_access;
mod transmission_settings;
use health_throttle::{
    CorruptTimestampPolicy, is_destructive_poll_throttled, is_health_poll_throttled,
};
#[cfg(test)]
use prowlarr_sync::sync_prowlarr_apps;
#[cfg(test)]
use seerr_sync::sync_seerr_servers;
use servarr_access::{ServarrAccess, resolve_servarr_access};
use transmission_access::{TransmissionAccess, resolve_transmission_access};

fn app_type_to_kind(app_type: &AppType) -> Option<AppKind> {
    match app_type {
        AppType::Sonarr => Some(AppKind::Sonarr),
        AppType::Radarr => Some(AppKind::Radarr),
        AppType::Lidarr => Some(AppKind::Lidarr),
        AppType::Prowlarr => Some(AppKind::Prowlarr),
        _ => None,
    }
}

const FIELD_MANAGER: &str = "servarr-operator";

// Prowlarr/Seerr cleanup finalizers for Servarr v3 apps (Sonarr/Radarr/Lidarr). Module-level
// so both `reconcile()` and its tests reference the same source of truth.
const PROWLARR_FINALIZER: &str = "servarr.dev/prowlarr-sync";
// Issue #44: value intentionally unchanged from "servarr.dev/overseerr-sync" — this string is
// already attached to existing ServarrApp objects' metadata.finalizers. Changing it would orphan
// the finalizer on any CR that has it: nothing would ever match the old string to remove it, and
// the object would hang in Terminating forever on delete.
const SEERR_FINALIZER: &str = "servarr.dev/overseerr-sync";

#[derive(Debug, Error)]
pub enum Error {
    /// Message is already log-safe: [`kube_err_summary`] strips raw API server response content
    /// before this variant's `Display` ever renders it, so no separate sanitizer method is
    /// needed for logging (see [`Self::public_summary`] for the stricter tenant-facing summary).
    #[error("Kubernetes API error: {}", kube_err_summary(.0))]
    Kube(#[source] kube::Error),
    #[error("Serialization error: {0}")]
    Serialization(#[source] serde_json::Error),
    #[error("app defaults error: {0}")]
    AppDefaults(String),
    #[error("finalizer cleanup pending retry")]
    CleanupPending,
    /// The builders would make objects named `unknown-*` from a missing name.
    #[error("the ServarrApp has no metadata.name")]
    MissingName,
    /// The Secret name is a fixed operator name that tenant content must not take over.
    #[error(
        "Secret {0} exists and this ServarrApp does not own it: rename or delete it so the \
         operator can write its derived rpc-password Secret"
    )]
    SecretNotOwned(String),
}

impl Error {
    /// Returns a tenant-safe summary, stricter than the already-log-safe `Display` output (e.g.
    /// collapsing some `Kube` variants further via [`kube_err_public_summary`]) for surfacing in
    /// CR status fields visible to the tenant.
    pub fn public_summary(&self) -> String {
        match self {
            Self::Kube(e) => kube_err_public_summary(e),
            other => other.to_string(),
        }
    }
}

pub fn print_crd() -> Result<()> {
    let crd = servarr_crds::crd_with_legacy_field_aliases::<ServarrApp>();
    let yaml = serde_yaml::to_string(&crd)?;
    println!("{yaml}");
    Ok(())
}

/// # Shutdown
///
/// The caller must call [`Context::drain_event_publish_tasks`] on this same `ctx` after this
/// function returns, and must not reuse `ctx` afterward -- this function no longer self-drains
/// (#755).
pub async fn run(server_state: crate::server::ServerState, ctx: Arc<Context>) -> Result<()> {
    // Validate that every AppType has a complete entry in image-defaults.toml.
    // Fail fast at startup rather than panicking inside the reconcile hot path.
    servarr_crds::AppDefaults::validate_all()
        .map_err(|e| anyhow::anyhow!("image-defaults.toml validation failed: {e}"))?;

    let (apps, deployments, services, config_maps, secrets) =
        if let Some(ref ns) = ctx.watch_namespace {
            (
                Api::<ServarrApp>::namespaced(ctx.client.clone(), ns),
                Api::<Deployment>::namespaced(ctx.client.clone(), ns),
                Api::<Service>::namespaced(ctx.client.clone(), ns),
                Api::<ConfigMap>::namespaced(ctx.client.clone(), ns),
                Api::<Secret>::namespaced(ctx.client.clone(), ns),
            )
        } else {
            (
                Api::<ServarrApp>::all(ctx.client.clone()),
                Api::<Deployment>::all(ctx.client.clone()),
                Api::<Service>::all(ctx.client.clone()),
                Api::<ConfigMap>::all(ctx.client.clone()),
                Api::<Secret>::all(ctx.client.clone()),
            )
        };

    // Build a reflector store so the secret watcher mapper can look up which
    // ServarrApps reference a changed secret without an async API call.
    let (app_store, app_writer) = reflector::store::<ServarrApp>();
    let app_store_for_watcher = app_store.clone();

    // Background task: keep the store up-to-date by watching ServarrApps.
    // This runs independently of the Controller's own internal watcher.
    let apps_for_reflector = if let Some(ref ns) = ctx.watch_namespace {
        Api::<ServarrApp>::namespaced(ctx.client.clone(), ns)
    } else {
        Api::<ServarrApp>::all(ctx.client.clone())
    };
    tokio::spawn(async move {
        let mut seen = series_prune::SeenApps::default();
        reflector::reflector(
            app_writer,
            watcher::watcher(apps_for_reflector, watcher::Config::default()),
        )
        // A deleted app must not leave its metric series behind (#835).
        .for_each(move |event| {
            match event {
                Ok(ref event) => {
                    for app in seen.gone(event) {
                        observation::remove_series(&app);
                        download_loops::remove_series(&app);
                    }
                }
                Err(ref e) => warn!(error = %e, "ServarrApp watch failed"),
            }
            std::future::ready(())
        })
        .await;
    });

    info!("Starting Servarr Operator controller");
    server_state.set_ready();

    Controller::new(apps, watcher::Config::default())
        .owns(deployments, watcher::Config::default())
        .owns(services, watcher::Config::default())
        .owns(config_maps, watcher::Config::default())
        // Watch admin-credential secrets: when a secret changes, enqueue all
        // ServarrApps that reference it so credential rotation propagates immediately.
        .watches(secrets, watcher::Config::default(), move |secret| {
            let secret_name = secret.name_any();
            app_store_for_watcher
                .state()
                .into_iter()
                .filter(move |app| {
                    app.spec
                        .admin_credentials
                        .as_ref()
                        .is_some_and(|ac| ac.secret_name == secret_name)
                })
                .map(|app| ObjectRef::from_obj(&*app))
                .collect::<Vec<_>>()
        })
        .shutdown_on_signal()
        .run(reconcile, error_policy, ctx.clone())
        .for_each(|res| async move {
            match res {
                Ok(o) => info!(?o, "reconciled"),
                Err(e) => error!(%e, "reconcile error"),
            }
        })
        .await;

    // `ctx.event_publish_tasks` (any `error_policy` Event publish this stream's own
    // completion doesn't wait for, #752) is drained process-wide in `main.rs` after its
    // `tokio::select!` resolves, not here -- see `Context::drain_event_publish_tasks` (#755).

    Ok(())
}

/// The tenant-visible content of one Kubernetes Event.
///
/// `note` is a [`TenantSafeMessage`], not a `String`. A raw error `Display` or an API response
/// body therefore cannot become the note of a published Event. This is the same guard that
/// [`Condition::ok`] applies to status Conditions. Events are the other tenant-visible surface
/// this operator writes, so both surfaces now use one message type. (#747)
///
/// [`publish_event`] builds the `kube` [`Event`] from this struct. No call site builds that
/// struct itself, so no call site can pass a raw `String` note.
///
/// `reason` and `action` are `&'static str`. Both are stable operator-authored identifiers.
/// `reason` is also a metric label, so a runtime value would be unbounded cardinality.
struct TenantEvent {
    type_: EventType,
    reason: &'static str,
    note: TenantSafeMessage,
    action: &'static str,
}

/// The largest `note` the `events.k8s.io/v1` API accepts, in bytes.
///
/// The API server measures this field in bytes, not characters. Several notes here contain an
/// em dash, which is 3 bytes, so a character count would let an oversized note through.
const MAX_EVENT_NOTE_BYTES: usize = 1024;

/// Cut `note` to the length the Events API accepts.
///
/// An oversized note makes the API server reject the publish, so the tenant loses the whole
/// event rather than the tail of one message. Some call sites cap their own input, but a cap
/// repeated at each call site drifts as sites are added. Every note passes through
/// [`publish_event`], so the guard belongs here instead. (#747)
///
/// The cut lands on a character boundary. A byte-count cut through a multi-byte character
/// would panic.
fn clamp_event_note(note: &str) -> String {
    const ELLIPSIS: &str = "...";
    if note.len() <= MAX_EVENT_NOTE_BYTES {
        return note.to_string();
    }
    let mut end = MAX_EVENT_NOTE_BYTES - ELLIPSIS.len();
    while end > 0 && !note.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ELLIPSIS}", &note[..end])
}

/// Publish `event` and warn (never panic or silently drop) if the publish itself fails --
/// RBAC restriction, API server unavailable, namespace being torn down. The underlying
/// reconcile/operation error is expected to already be logged by the caller; this only
/// covers the Event mechanism itself going dark, and counts the failure so persistent
/// `events.k8s.io` breakage is visible in metrics, not just scattered log lines. (#646)
///
/// This is the single publish path for every Event in this file. Every Event is advisory. A
/// failed publish never fails the reconcile, because no Event this operator writes carries
/// state that the reconcile itself depends on. The warn line and the failure metric are how a
/// lost Event stays visible. (#746)
///
/// The warning names the object. No reconcile function here carries a `#[instrument]` span, so
/// without that field the log line does not say which app lost its Event. The metric stays
/// labelled by `reason` alone -- an object label would grow one time series per app, which is
/// unbounded cardinality. (#744)
async fn publish_event(
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    event: TenantEvent,
) {
    let TenantEvent {
        type_,
        reason,
        note,
        action,
    } = event;
    let kube_event = Event {
        type_,
        reason: reason.to_string(),
        note: Some(clamp_event_note(note.as_ref())),
        action: action.to_string(),
        secondary: None,
    };
    if let Err(e) = recorder.publish(&kube_event, obj_ref).await {
        warn!(
            error = %kube_err_summary(&e),
            reason = %reason,
            object = %obj_ref.name.as_deref().unwrap_or("<unknown>"),
            "failed to publish event"
        );
        increment_event_publish_failure(reason);
    }
}

/// Publishes the `DeprecatedImageOverride` Warning Event for an app resolving its image via the
/// legacy `DEFAULT_IMAGE_OVERSEERR_*` env var fallback (#534). Advisory only -- callers should
/// log rather than fail the reconcile on an Events-API hiccup.
async fn publish_deprecated_image_override(
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    app_type: &str,
) {
    publish_event(
        recorder,
        obj_ref,
        TenantEvent {
            type_: EventType::Warning,
            reason: "DeprecatedImageOverride",
            note: TenantSafeMessage::new(format!(
                "image resolved via deprecated DEFAULT_IMAGE_OVERSEERR_* env var \
                 fallback — rename defaultImages.overseerr to defaultImages.{app_type} \
                 in your Helm values"
            )),
            action: "BuildDeployment",
        },
    )
    .await
}

/// Publish the terminal `ReconcileSuccess` Event at the end of a successful reconcile.
///
/// Advisory, like every other Event this operator writes. A failed publish does not fail the
/// reconcile. Every resource is already reconciled when this runs, and
/// `increment_reconcile_total(.., "success")` already recorded the success. To return an error
/// here would make three signals disagree about one reconcile: the success counter would say
/// success, the reconcile result would say failure, and the publish-failure metric would stay
/// at zero. It would also send an otherwise-complete reconcile down the error-backoff requeue
/// path, which repeats real work because one informational write failed.
///
/// The loss is not silent. `publish_event` warns with the object name and increments
/// `servarr_operator_event_publish_failures_total` under the `ReconcileSuccess` label. (#746)
async fn publish_reconcile_success(
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    duration: f64,
) {
    publish_event(
        recorder,
        obj_ref,
        TenantEvent {
            type_: EventType::Normal,
            reason: "ReconcileSuccess",
            note: TenantSafeMessage::new(format!("All resources reconciled in {duration:.2}s")),
            action: "Reconcile",
        },
    )
    .await;
}

pub async fn reconcile(app: Arc<ServarrApp>, ctx: Arc<Context>) -> Result<Action, Error> {
    if app.metadata.name.is_none() {
        return Err(Error::MissingName);
    }
    let client = &ctx.client;
    let name = app.name_any();
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let pp = PatchParams::apply(FIELD_MANAGER).force();

    let recorder = Recorder::new(client.clone(), ctx.reporter.clone());
    let obj_ref = app.object_ref(&());

    info!(%name, %ns, app_type = %app.spec.app, "reconciling");

    let app_type = app.spec.app.as_str();
    let start_time = std::time::Instant::now();

    // Prowlarr cleanup finalizer for Servarr v3 apps
    if matches!(
        app.spec.app,
        AppType::Sonarr | AppType::Radarr | AppType::Lidarr
    ) {
        if app.metadata.deletion_timestamp.is_some() {
            // App is being deleted — clean up Prowlarr registration
            let prowlarr_result = cleanup_prowlarr_registration(
                client,
                &app,
                &ns,
                &recorder,
                &obj_ref,
                ctx.app_api_base_override.as_deref(),
            )
            .await;
            if let Err(ref e) = prowlarr_result {
                warn!(%name, error = %e, "failed to clean up Prowlarr registration");
            }
            // App is being deleted — clean up Seerr registration
            let seerr_result = cleanup_seerr_registration(
                client,
                &app,
                &ns,
                &recorder,
                &obj_ref,
                ctx.app_api_base_override.as_deref(),
            )
            .await;
            if let Err(ref e) = seerr_result {
                warn!(%name, error = %e, "failed to clean up Seerr registration");
            }

            // Drop a finalizer only once its cleanup has actually completed — succeeded
            // outright, or proved the downstream target already gone (see the terminal
            // handling in `cleanup_prowlarr_registration`/`cleanup_seerr_registration`,
            // which folds that case into `Ok`). A transient failure keeps its finalizer so
            // the cleanup it gates is retried on the next reconcile instead of being
            // silently dropped.
            let existing_finalizers = app.metadata.finalizers.clone().unwrap_or_default();
            let finalizers: Vec<String> = existing_finalizers
                .iter()
                .filter(|x| {
                    !(prowlarr_result.is_ok() && *x == PROWLARR_FINALIZER
                        || seerr_result.is_ok() && *x == SEERR_FINALIZER)
                })
                .cloned()
                .collect();

            if finalizers != existing_finalizers {
                let sa_api = Api::<ServarrApp>::namespaced(client.clone(), &ns);
                let patch = serde_json::json!({
                    "metadata": { "finalizers": finalizers }
                });
                sa_api
                    .patch(&name, &PatchParams::default(), &Patch::Merge(patch))
                    .await
                    .map_err(Error::Kube)?;
            }

            // A cleanup finalizer still present after the filter means its cleanup is still
            // pending (it transiently failed) — surface an error so `error_policy` requeues,
            // instead of `Ok(Action::await_change())`, which would otherwise wait indefinitely
            // for an unrelated watch event. A finalizer that was never present to begin with
            // (e.g. no Prowlarr/Seerr sync was ever configured for this namespace) never
            // blocks progress here, even if its no-op cleanup attempt happened to hit a
            // transient error of its own (e.g. the ServarrApps list call failing).
            let still_pending = finalizers
                .iter()
                .any(|x| x == PROWLARR_FINALIZER || x == SEERR_FINALIZER);
            if still_pending {
                return Err(Error::CleanupPending);
            }
            return Ok(Action::await_change());
        }

        // Ensure finalizer is present if a Prowlarr with sync enabled exists
        let has_prowlarr_finalizer = app
            .metadata
            .finalizers
            .as_ref()
            .is_some_and(|f| f.contains(&PROWLARR_FINALIZER.to_string()));
        if !has_prowlarr_finalizer && prowlarr_sync_exists(client, &ns).await {
            let sa_api = Api::<ServarrApp>::namespaced(client.clone(), &ns);
            let mut finalizers = app.metadata.finalizers.clone().unwrap_or_default();
            finalizers.push(PROWLARR_FINALIZER.to_string());
            let patch = serde_json::json!({
                "metadata": { "finalizers": finalizers }
            });
            sa_api
                .patch(&name, &PatchParams::default(), &Patch::Merge(patch))
                .await
                .map_err(Error::Kube)?;
        }

        // Ensure Seerr finalizer is present if an Seerr with sync enabled exists
        let has_seerr_finalizer = app
            .metadata
            .finalizers
            .as_ref()
            .is_some_and(|f| f.contains(&SEERR_FINALIZER.to_string()));
        if !has_seerr_finalizer && seerr_sync_exists(client, &ns).await {
            let sa_api = Api::<ServarrApp>::namespaced(client.clone(), &ns);
            let mut finalizers = app.metadata.finalizers.clone().unwrap_or_default();
            finalizers.push(SEERR_FINALIZER.to_string());
            let patch = serde_json::json!({
                "metadata": { "finalizers": finalizers }
            });
            sa_api
                .patch(&name, &PatchParams::default(), &Patch::Merge(patch))
                .await
                .map_err(Error::Kube)?;
        }
    }

    // Check for restore-from-backup annotation
    let restore_condition = if let Some(restore_id) = app
        .metadata
        .annotations
        .as_ref()
        .and_then(|a| a.get("servarr.dev/restore-from"))
        .cloned()
    {
        let now = chrono_now();
        let result = maybe_restore_backup(
            client,
            &app,
            &restore_id,
            &recorder,
            &obj_ref,
            ctx.app_api_base_override.as_deref(),
        )
        .await;
        Some(result_to_condition(
            result,
            ConditionSpec {
                condition_type: condition_types::RESTORE_READY,
                ok_reason: "RestoreComplete",
                ok_message: TenantSafeMessage::new(format!("Restored from backup {restore_id}")),
                fail_reason: "RestoreFailed",
                fail_log: "restore-from-backup failed",
            },
            &name,
            &now,
        ))
    } else {
        None
    };

    // The Deployment mounts the derived rpc-password Secret, so it must exist first (#848).
    rpc_password::ensure_rpc_password_secret(client, &app, &ns, &recorder, &obj_ref).await?;

    // The bastion Secret and ConfigMap come first: a new pod mounts keys of them with
    // subPath, and a key that does not exist yet becomes a directory.
    // Build and apply SSH bastion authorized-keys Secret
    if let Some(secret) = servarr_resources::secret::build_authorized_keys(&app) {
        let secret_name = secret.metadata.name.as_deref().unwrap_or(&name);
        let secret_api = Api::<Secret>::namespaced(client.clone(), &ns);
        tracing::debug!(%name, secret_name, "SSA: applying SSH bastion authorized-keys Secret");
        secret_api
            .patch(secret_name, &pp, &Patch::Apply(&secret))
            .await
            .map_err(Error::Kube)?;
    }

    // The sshd settings of the SSH bastion and the file server, before the Deployment.
    let sshd_settings = [
        servarr_resources::configmap::build_ssh_bastion_restricted_rsync(&app),
        servarr_resources::file_server::build_config(&app),
    ];
    for cm in sshd_settings.into_iter().flatten() {
        let cm_name = cm.metadata.name.as_deref().unwrap_or(&name);
        let cm_api = Api::<ConfigMap>::namespaced(client.clone(), &ns);
        tracing::debug!(%name, cm_name, "SSA: applying sshd settings ConfigMap");
        cm_api
            .patch(cm_name, &pp, &Patch::Apply(&cm))
            .await
            .map_err(Error::Kube)?;
    }

    // Build and apply Deployment
    let deployment = servarr_resources::deployment::build(&app, &ctx.image_overrides)
        .map_err(Error::AppDefaults)?;
    let deploy_api = Api::<Deployment>::namespaced(client.clone(), &ns);

    // Issue #534: a stale DEFAULT_IMAGE_OVERSEERR_* env var (e.g. from a Helm release
    // upgraded with --reuse-values) can silently drive this app's image via the legacy
    // fallback in load_image_overrides. A tracing warn! alone is invisible to a user who
    // isn't reading operator logs; surface it as a Warning Event too. Only when the
    // fallback can actually be in effect: an explicit `spec.image` always outranks the env
    // override (see deployment::build's merge order), so publishing this for an app that
    // pins its own image would be actively wrong. This is advisory, not load-bearing --
    // never fail the reconcile over an Events-API hiccup for a deprecation notice.
    if app.spec.image.is_none() && ctx.legacy_image_override_apps.contains(app_type) {
        publish_deprecated_image_override(&recorder, &obj_ref, app_type).await;
    }

    // Issue #638: even a correctly-named DEFAULT_IMAGE_<APP>_* env var can go stale after
    // `helm upgrade --reuse-values`, which freezes the *entire* previous release's computed
    // values -- including a defaultImages.<app> value that only ever resolved from the
    // chart's own values.yaml default, not from anything the user passed via --set/-f. Compare
    // the env-supplied override against this binary's own compiled-in default (image-defaults
    // .toml, embedded at build time) so a routine version bump doesn't silently keep running
    // the old image with nothing but a startup log line to notice it. Skip apps already
    // covered by the legacy-rename warning above -- that's the same underlying value, and a
    // second Event for it would be redundant. This is advisory: a real, intentional pin that
    // happens to differ from the current default is indistinguishable from a stale one, so the
    // message must not assert staleness as fact.
    //
    // `deployment::build` already resolved `AppDefaults` for this same `app.spec.app` a few
    // lines above (and would have failed the reconcile via `Error::AppDefaults` if it
    // couldn't) -- a second failure here would mean image-defaults.toml changed shape between
    // the two calls, which can't happen within one reconcile. Warn rather than silently
    // skipping so a future refactor that breaks that invariant doesn't go unnoticed.
    let builtin_image_defaults = AppDefaults::try_for_app(&app.spec.app).inspect_err(|e| {
        warn!(
            %name, %app_type, error = %e,
            "AppDefaults::try_for_app failed for the StaleDefaultImage check -- should be \
             unreachable since deployment::build already resolved defaults for this app_type"
        );
    });
    if app.spec.image.is_none()
        && !ctx.legacy_image_override_apps.contains(app_type)
        && let Some(env_override) = ctx.image_overrides.get(app_type)
        && let Ok(builtin) = builtin_image_defaults.as_ref()
    {
        // `deployment::build` deploys `env_override.merge_with(&builtin.image)`, not the raw
        // override -- a partial override (only REPO or only TAG set) inherits the other half
        // from the builtin default and is *not* stale on that half. Compare the same merged,
        // effective image that actually gets deployed, or a repo-only override would report a
        // phantom tag mismatch against an empty env tag every single reconcile.
        let effective = env_override.clone().merge_with(&builtin.image);
        if effective.repository != builtin.image.repository || effective.tag != builtin.image.tag {
            publish_event(
                &recorder,
                &obj_ref,
                TenantEvent {
                    type_: EventType::Warning,
                    reason: "StaleDefaultImage",
                    note: TenantSafeMessage::new(format!(
                        "image resolved via defaultImages.{app_type} Helm value \
                         ({effective_repo}:{effective_tag}) which differs from this \
                         operator version's built-in default ({builtin_repo}:{builtin_tag}) \
                         -- if this is left over from `helm upgrade --reuse-values`, \
                         re-run with --reset-then-reuse-values (Helm 3.14+) or remove the \
                         override; if intentional, ignore this warning",
                        effective_repo = effective.repository,
                        effective_tag = effective.tag,
                        builtin_repo = builtin.image.repository,
                        builtin_tag = builtin.image.tag,
                    )),
                    action: "BuildDeployment",
                },
            )
            .await;
        }
    }

    // #542: appConfig.transmission.auth is superseded by adminCredentials when both are
    // set (deployment::build silently drops the legacy env vars to avoid an SSA conflict,
    // #536). A tracing warn! alone is invisible to a user who isn't reading operator logs,
    // same reasoning as DeprecatedImageOverride above — surface it as a Warning Event too.
    if app.spec.app == AppType::Transmission
        && app.spec.admin_credentials.is_some()
        && matches!(&app.spec.app_config, Some(AppConfig::Transmission(tc)) if tc.auth.is_some())
    {
        publish_event(
            &recorder,
            &obj_ref,
            TenantEvent {
                type_: EventType::Warning,
                reason: "DeprecatedTransmissionAuth",
                note: TenantSafeMessage::new(
                    "appConfig.transmission.auth is deprecated since v1.3 and ignored while \
                     spec.adminCredentials is set — remove appConfig.transmission.auth",
                ),
                action: "BuildDeployment",
            },
        )
        .await;
    }

    // A requested migration that the gates stop must not be silent (#547).
    if servarr_resources::seerr_migration::requested(&app.spec) {
        let blockers = servarr_resources::seerr_migration::blockers(&app.spec);
        if !blockers.is_empty() {
            publish_event(
                &recorder,
                &obj_ref,
                TenantEvent {
                    type_: EventType::Warning,
                    reason: "SeerrMigrationSkipped",
                    note: TenantSafeMessage::new(format!(
                        "appConfig.seerr.migrateConfigOwnership does not run while these are \
                         set: {}",
                        blockers.join(", ")
                    )),
                    action: "BuildDeployment",
                },
            )
            .await;
        }
    }

    // Issue #44: an AppType rename (e.g. Overseerr -> Seerr) changes the
    // `app.kubernetes.io/name` selector label baked into
    // Deployment.spec.selector.matchLabels. That field is immutable on
    // apps/v1, so SSA-patching an existing Deployment whose live selector no
    // longer matches the desired one is rejected by the API server, wedging
    // reconciliation forever. Detect that drift and delete the stale
    // Deployment first so the patch below recreates it fresh. PVCs are owned
    // by the ServarrApp CR, not the Deployment (see servarr_resources::pvc),
    // so deleting the Deployment never touches persisted data.
    match deploy_api.get(&name).await {
        // Not adopting `cleanup::ClassifyCleanupSeverity` here (see #660): this is a normal
        // reconcile-path get-or-create check, not a finalizer/cleanup path — no
        // Terminal/Transient retry duality, no Event to publish. Sharing the underlying 404
        // check is enough; see `servarr_api::k8s::is_kube_not_found`.
        Err(e) if servarr_api::k8s::is_kube_not_found(&e) => {}
        Err(e) => return Err(Error::Kube(e)),
        Ok(existing) => {
            // Only ever delete a Deployment this ServarrApp owns. A foreign
            // object with a colliding name must not be torn down by our
            // reconcile; the SSA patch below will surface any real conflict.
            let owned_by_app = existing
                .metadata
                .owner_references
                .as_deref()
                .unwrap_or_default()
                .iter()
                .any(|r| Some(r.uid.as_str()) == app.metadata.uid.as_deref());
            if owned_by_app {
                let live_selector = existing
                    .spec
                    .as_ref()
                    .and_then(|s| s.selector.match_labels.as_ref());
                let desired_selector = deployment
                    .spec
                    .as_ref()
                    .and_then(|s| s.selector.match_labels.as_ref());
                if live_selector != desired_selector {
                    warn!(
                        %name,
                        "Deployment selector changed (immutable field) — deleting to recreate"
                    );
                    deploy_api
                        .delete(&name, &DeleteParams::default())
                        .await
                        .map_err(Error::Kube)?;
                }
            }
        }
    }

    tracing::debug!(%name, "SSA: applying Deployment");
    deploy_api
        .patch(&name, &pp, &Patch::Apply(&deployment))
        .await
        .map_err(Error::Kube)?;

    // Check for drift: read back the Deployment and compare only operator-managed fields.
    // Kubernetes adds default fields (terminationGracePeriodSeconds, dnsPolicy, etc.)
    // so we check that our desired fields are a subset of the actual state.
    tracing::debug!(%name, "getting Deployment for drift check");
    let applied_deploy = deploy_api.get(&name).await.map_err(Error::Kube)?;
    if let (Some(desired_spec), Some(actual_spec)) =
        (deployment.spec.as_ref(), applied_deploy.spec.as_ref())
    {
        let desired_json = match serde_json::to_value(&desired_spec.template) {
            Ok(v) => v,
            Err(e) => {
                warn!(%name, error = %e, "drift check: failed to serialize desired template, skipping");
                return Ok(Action::requeue(Duration::from_secs(300)));
            }
        };
        let actual_json = match serde_json::to_value(&actual_spec.template) {
            Ok(v) => v,
            Err(e) => {
                warn!(%name, error = %e, "drift check: failed to serialize actual template, skipping");
                return Ok(Action::requeue(Duration::from_secs(300)));
            }
        };
        if !json_is_subset(&desired_json, &actual_json) {
            let diff = json_diff_paths(&desired_json, &actual_json, "".to_string());
            warn!(%name, "deployment drift detected, re-applying");
            tracing::debug!(%name, ?diff, "drift details");
            // Advisory, not load-bearing (#646) -- an Events-API hiccup here must not fail
            // an otherwise-successful drift correction.
            publish_event(
                &recorder,
                &obj_ref,
                TenantEvent {
                    type_: EventType::Warning,
                    reason: "DriftDetected",
                    note: TenantSafeMessage::new(
                        "Deployment pod template differs from desired state",
                    ),
                    action: "DriftCheck",
                },
            )
            .await;
            increment_drift_corrections(app_type, &ns, "Deployment");
            // Re-apply to correct drift
            tracing::debug!(%name, "SSA: re-applying Deployment (drift correction)");
            deploy_api
                .patch(&name, &pp, &Patch::Apply(&deployment))
                .await
                .map_err(Error::Kube)?;
        }
    }

    // Build and apply Service. The Service name may differ from the app name
    // when `service_name` is set, so the SSA URL must use the service name.
    let service = servarr_resources::service::build(&app).map_err(Error::AppDefaults)?;
    let svc_name = servarr_resources::common::service_name(&app);
    let svc_api = Api::<Service>::namespaced(client.clone(), &ns);
    tracing::debug!(%svc_name, "SSA: applying Service");
    svc_api
        .patch(&svc_name, &pp, &Patch::Apply(&service))
        .await
        .map_err(Error::Kube)?;

    // Build and apply PVCs (get-or-create to avoid mutating immutable fields). A protected
    // config volume with no resolvable StorageClass is refused with a Condition instead of
    // landing on the cluster default (#820).
    let pvc_plan =
        servarr_resources::pvc::build_all(&app, ctx.default_config_storage_class.as_deref())
            .map_err(Error::AppDefaults)?;
    let has_protected_config =
        !pvc_plan.blocked_config_claims.is_empty() || !pvc_plan.protected_claims.is_empty();
    let pvc_now = chrono_now();
    let config_storage_problem = pvc_apply::apply(pvc_apply::PvcApplyRequest {
        client,
        ns: &ns,
        plan: pvc_plan,
        recorder: &recorder,
        obj_ref: &obj_ref,
        now: &pvc_now,
    })
    .await?;
    // Only reported for apps that own a protected config claim (#820); every other app keeps
    // its status free of a condition that cannot fail.
    let config_storage_condition = if has_protected_config {
        Some(config_storage_problem.unwrap_or_else(|| {
            Condition::ok(
                condition_types::CONFIG_STORAGE_READY,
                "Configured",
                TenantSafeMessage::new("Protected config claim has a resolved StorageClass"),
                &pvc_now,
            )
        }))
    } else {
        None
    };

    // Build and apply NetworkPolicy.
    // Enabled when: network_policy_config is set (takes precedence), or the
    // boolean network_policy flag is true (default).
    let has_explicit_config = app.spec.network_policy_config.is_some();
    let network_policy_enabled = has_explicit_config || app.spec.network_policy.unwrap_or(true);
    if has_explicit_config && app.spec.network_policy == Some(false) {
        tracing::debug!(
            app = %name,
            "network_policy_config is set; overriding network_policy=false"
        );
    }
    if network_policy_enabled {
        let np = servarr_resources::networkpolicy::build(&app, ctx.operator_namespace.as_deref())
            .map_err(Error::AppDefaults)?;
        let np_api = Api::<NetworkPolicy>::namespaced(client.clone(), &ns);
        tracing::debug!(%name, "SSA: applying NetworkPolicy");
        np_api
            .patch(&name, &pp, &Patch::Apply(&np))
            .await
            .map_err(Error::Kube)?;
    }

    // Build and apply ConfigMap (Transmission settings, SABnzbd whitelist)
    if let Some(cm) = servarr_resources::configmap::build(&app) {
        let cm_name = cm.metadata.name.as_deref().unwrap_or(&name);
        let cm_api = Api::<ConfigMap>::namespaced(client.clone(), &ns);
        tracing::debug!(%name, cm_name, "SSA: applying ConfigMap");
        cm_api
            .patch(cm_name, &pp, &Patch::Apply(&cm))
            .await
            .map_err(Error::Kube)?;
    }

    // Build and apply tar-unpack ConfigMap (SABnzbd)
    if let Some(cm) = servarr_resources::configmap::build_tar_unpack(&app) {
        let cm_name = cm.metadata.name.as_deref().unwrap_or(&name);
        let cm_api = Api::<ConfigMap>::namespaced(client.clone(), &ns);
        tracing::debug!(%name, cm_name, "SSA: applying tar-unpack ConfigMap");
        cm_api
            .patch(cm_name, &pp, &Patch::Apply(&cm))
            .await
            .map_err(Error::Kube)?;
    }

    // Build and apply Prowlarr custom definitions ConfigMap
    if let Some(cm) = servarr_resources::configmap::build_prowlarr_definitions(&app) {
        let cm_name = cm.metadata.name.as_deref().unwrap_or(&name);
        let cm_api = Api::<ConfigMap>::namespaced(client.clone(), &ns);
        tracing::debug!(%name, cm_name, "SSA: applying Prowlarr definitions ConfigMap");
        cm_api
            .patch(cm_name, &pp, &Patch::Apply(&cm))
            .await
            .map_err(Error::Kube)?;
    }

    // Build and apply Bazarr init ConfigMap (pre-seeds config.yaml before first boot)
    if let Some(cm) = servarr_resources::configmap::build_bazarr_init(&app) {
        let cm_name = cm.metadata.name.as_deref().unwrap_or(&name);
        let cm_api = Api::<ConfigMap>::namespaced(client.clone(), &ns);
        tracing::debug!(%name, cm_name, "SSA: applying Bazarr init ConfigMap");
        cm_api
            .patch(cm_name, &pp, &Patch::Apply(&cm))
            .await
            .map_err(Error::Kube)?;
    }

    // Build and apply Unpackerr init ConfigMap (pre-seeds unpackerr.conf before first boot)
    if let Some(cm) = servarr_resources::configmap::build_unpackerr_init(&app) {
        let cm_name = cm.metadata.name.as_deref().unwrap_or(&name);
        let cm_api = Api::<ConfigMap>::namespaced(client.clone(), &ns);
        tracing::debug!(%name, cm_name, "SSA: applying Unpackerr init ConfigMap");
        cm_api
            .patch(cm_name, &pp, &Patch::Apply(&cm))
            .await
            .map_err(Error::Kube)?;
    }

    // Auto-create API key Secret if apiKeySecret is set and the Secret is absent.
    // Uses a get-then-create pattern so an existing key is never overwritten.
    tracing::debug!(%name, "ensuring API key secret");
    ensure_api_key_secret(client, &app).await?;

    // For Servarr v3 apps (Sonarr/Radarr/Lidarr/Prowlarr) credentials are applied
    // via PUT /api/v3/config/host after each pod start (sync_admin_credentials).
    // Patch a checksum annotation on the pod template so Kubernetes rolls pods
    // when the Secret rotates, giving sync_admin_credentials a fresh target.
    //
    // Transmission MUST NOT get a checksum annotation: the LSIO init script
    // rewrites settings.json on every container start, so a rolling update would
    // race and reset auth to false before the next reconcile can re-apply it.
    let needs_rollout_on_secret_change = matches!(
        app.spec.app,
        AppType::Sonarr | AppType::Radarr | AppType::Lidarr | AppType::Prowlarr
    );
    if needs_rollout_on_secret_change && let Some(ref ac) = app.spec.admin_credentials {
        tracing::debug!(%name, secret_name = %ac.secret_name, "patching admin credentials checksum");
        patch_admin_credentials_checksum(client, &app, &ac.secret_name).await?;
    }

    // Build and apply HTTPRoute or TCPRoute (if gateway enabled)
    // Gateway API types use DynamicObject since they're not in k8s-openapi
    if cleanuparr_bootstrap::holds_route(&app) {
        // The first-run routes of Cleanuparr need no login (#785).
        tracing::debug!(%name, "holding the route until the Cleanuparr bootstrap is ready");
    } else if houndarr_bootstrap::holds_route(&app) {
        // The first-run routes of Houndarr need no login (#786).
        tracing::debug!(%name, "holding the route until the Houndarr bootstrap is ready");
    } else if let Some(route) =
        servarr_resources::tcproute::build(&app).map_err(Error::AppDefaults)?
    {
        // TCPRoute takes precedence when route_type is Tcp or TLS is enabled
        let api_resource = kube::discovery::ApiResource {
            group: "gateway.networking.k8s.io".into(),
            version: "v1alpha2".into(),
            api_version: "gateway.networking.k8s.io/v1alpha2".into(),
            kind: "TCPRoute".into(),
            plural: "tcproutes".into(),
        };
        let route_api =
            Api::<kube::api::DynamicObject>::namespaced_with(client.clone(), &ns, &api_resource);
        let route_data = serde_json::to_value(&route).map_err(Error::Serialization)?;
        tracing::debug!(%name, "SSA: applying TCPRoute");
        route_api
            .patch(&name, &pp, &Patch::Apply(route_data))
            .await
            .map_err(Error::Kube)?;
    } else if let Some(route) =
        servarr_resources::httproute::build(&app).map_err(Error::AppDefaults)?
    {
        let api_resource = kube::discovery::ApiResource {
            group: "gateway.networking.k8s.io".into(),
            version: "v1".into(),
            api_version: "gateway.networking.k8s.io/v1".into(),
            kind: "HTTPRoute".into(),
            plural: "httproutes".into(),
        };
        let route_api =
            Api::<kube::api::DynamicObject>::namespaced_with(client.clone(), &ns, &api_resource);
        let route_data = serde_json::to_value(&route).map_err(Error::Serialization)?;
        tracing::debug!(%name, "SSA: applying HTTPRoute");
        route_api
            .patch(&name, &pp, &Patch::Apply(route_data))
            .await
            .map_err(Error::Kube)?;
    }

    // Build and apply cert-manager Certificate (if TLS is enabled)
    if let Some(cert) = servarr_resources::certificate::build(&app).map_err(Error::AppDefaults)? {
        let api_resource = kube::discovery::ApiResource {
            group: "cert-manager.io".into(),
            version: "v1".into(),
            api_version: "cert-manager.io/v1".into(),
            kind: "Certificate".into(),
            plural: "certificates".into(),
        };
        let cert_api =
            Api::<kube::api::DynamicObject>::namespaced_with(client.clone(), &ns, &api_resource);
        let cert_data = serde_json::to_value(&cert).map_err(Error::Serialization)?;
        tracing::debug!(%name, "SSA: applying Certificate");
        cert_api
            .patch(&name, &pp, &Patch::Apply(cert_data))
            .await
            .map_err(Error::Kube)?;
    }

    // Resolve the Transmission client once per reconcile (base URL + adminCredentials secret +
    // TransmissionClient) and share it between check_api_health and check_download_client_health
    // -- both gate on the same apiHealthCheck.enabled flag, so building it twice means double
    // the Secret GETs and a redundant session-ID handshake against the same app (#499).
    let transmission_access: Option<Result<TransmissionAccess, String>> =
        if transmission_health_check_enabled(&app) {
            Some(
                match resolve_service_base_url(&app, &ns, ctx.app_api_base_override.as_deref()) {
                    Ok(base_url) => resolve_transmission_access(client, &app, &ns, &base_url).await,
                    Err(e) => Err(e),
                },
            )
        } else {
            None
        };

    // Resolve the Servarr-family api-key Secret once per reconcile and share it between
    // check_api_health and sync_admin_credentials -- both read the same Secret for the *arr
    // family and SABnzbd, so reading it twice means a doubled K8s API GET (#525). Gated on the
    // app types that read it and on at least one consumer being active, so a reconcile that
    // needs no key does no GET.
    let servarr_access: Option<ServarrAccess> = if servarr_api_key_needed(&app) {
        Some(resolve_servarr_access(client, &app, &ns).await)
    } else {
        None
    };

    // API health check and update check (non-blocking)
    let (health_condition, update_condition) = check_api_health(
        client,
        &app,
        ctx.app_api_base_override.as_deref(),
        transmission_access.as_ref(),
        servarr_access.as_ref(),
    )
    .await;
    // What the app reports about itself replaces the probe result, so one condition wins.
    let observation = observation::observe_app(
        client,
        &app,
        ctx.app_api_base_override.as_deref(),
        transmission_access.as_ref(),
        health_condition.as_ref(),
        &chrono_now(),
    )
    .await;
    let health_condition = observation.health.or(health_condition);
    let base_url = resolve_service_base_url(&app, &ns, ctx.app_api_base_override.as_deref());
    let loop_conditions =
        download_loops::check_and_announce(client, &app, base_url, &recorder, &obj_ref).await;

    // Admin credential sync via live API or env-var injection (Sonarr, Radarr, Lidarr,
    // Prowlarr, SABnzbd, Transmission, Jellyfin, Tautulli, Seerr, Bazarr). Not Cleanuparr,
    // Houndarr, Unpackerr -- see the sync_admin_credentials match's own `_ => return None`.
    let admin_creds_condition = sync_admin_credentials(
        client,
        &app,
        ctx.app_api_base_override.as_deref(),
        transmission_access.as_ref(),
        servarr_access.as_ref(),
    )
    .await;
    // If sync failed (app not ready yet), requeue sooner than the default 300s so
    // credentials are applied once the app becomes healthy.
    let admin_creds_pending = admin_creds_condition
        .as_ref()
        .map(|c| c.status != "True")
        .unwrap_or(false);

    // Backup scheduling (waits for the backup, within a limit)
    let backup_status = maybe_run_backup(
        client,
        &app,
        &recorder,
        &obj_ref,
        ctx.app_api_base_override.as_deref(),
    )
    .await;

    // Prowlarr cross-app sync (#977)
    let prowlarr_sync_condition = sync_steps::maybe_sync_prowlarr(
        client,
        &app,
        &ns,
        &recorder,
        &obj_ref,
        ctx.app_api_base_override.as_deref(),
    )
    .await;

    // Seerr cross-app sync (#977)
    let seerr_sync_condition = sync_steps::maybe_sync_seerr(
        client,
        &app,
        &ns,
        &recorder,
        &obj_ref,
        ctx.app_api_base_override.as_deref(),
    )
    .await;

    // Bazarr cross-app sync (#977)
    let bazarr_sync_condition =
        sync_steps::maybe_sync_bazarr(client, &app, &ns, ctx.app_api_base_override.as_deref())
            .await;

    // Subgen → Jellyfin sync (#977)
    let subgen_sync_condition =
        sync_steps::maybe_sync_subgen(client, &app, &ns, ctx.app_api_base_override.as_deref())
            .await;

    // Maintainerr cross-app sync (#977)
    let maintainerr_sync_condition =
        sync_steps::maybe_sync_maintainerr(client, &app, &ns, ctx.app_api_base_override.as_deref())
            .await;

    // Cleanuparr account bootstrap (#785). Sync and settings writes wait for a working key.
    let cleanuparr_bootstrap =
        cleanuparr_bootstrap::run(client, &app, ctx.app_api_base_override.as_deref()).await;

    // Cleanuparr cross-app sync (#977)
    let cleanuparr_sync_condition = sync_steps::maybe_sync_cleanuparr(
        client,
        &app,
        &ns,
        &cleanuparr_bootstrap,
        ctx.app_api_base_override.as_deref(),
    )
    .await;

    // Cleanuparr feature settings (#792). They run after the sync, which registers the *arr apps.
    let cleanuparr_config_condition = cleanuparr_settings::check(
        client,
        &app,
        &cleanuparr_bootstrap,
        ctx.app_api_base_override.as_deref(),
    )
    .await;

    // Houndarr account bootstrap (#786). Sync waits for a working login.
    let houndarr_bootstrap =
        houndarr_bootstrap::run(client, &app, ctx.app_api_base_override.as_deref()).await;

    // Houndarr cross-app sync (#977)
    let houndarr_sync_condition = sync_steps::maybe_sync_houndarr(
        client,
        &app,
        &ns,
        &houndarr_bootstrap,
        ctx.app_api_base_override.as_deref(),
    )
    .await;

    let peer_check =
        peer_blocklist::check_peer_blocklist(client, &app, &ns, transmission_access.as_ref()).await;
    let rpc_auth_condition =
        match resolve_service_base_url(&app, &ns, ctx.app_api_base_override.as_deref()) {
            Ok(url) => rpc_auth::check(&app, &url, &recorder, &obj_ref, &chrono_now()).await,
            Err(e) => {
                warn!(%name, error = %e, "cannot build the URL for the RPC authentication check");
                None
            }
        };

    let settings_condition = transmission_settings::check(
        &app,
        transmission_access.as_ref(),
        &recorder,
        &obj_ref,
        &chrono_now(),
    )
    .await;

    // Download-client data health (Transmission only, non-blocking). base_url_override is
    // applied further up when resolving transmission_access -- not needed again here.
    let download_data_condition =
        check_download_client_health(&app, &recorder, &obj_ref, transmission_access.as_ref()).await;

    // Update status
    tracing::debug!(%name, "updating status");
    update_status(
        client,
        &app,
        StatusConditions {
            health: health_condition,
            update: update_condition,
            admin_creds: admin_creds_condition,
            bazarr_sync: bazarr_sync_condition,
            subgen_sync: subgen_sync_condition,
            prowlarr_sync: prowlarr_sync_condition,
            seerr_sync: seerr_sync_condition,
            maintainerr_sync: maintainerr_sync_condition,
            cleanuparr_sync: cleanuparr_sync_condition,
            cleanuparr_bootstrap: cleanuparr_bootstrap.condition,
            cleanuparr_config: cleanuparr_config_condition,
            houndarr_sync: houndarr_sync_condition,
            houndarr_bootstrap: houndarr_bootstrap.condition,
            restore: restore_condition,
            rpc_auth: rpc_auth_condition,
            transmission_settings: settings_condition,
            download_data: download_data_condition,
            peer_check,
            queue_observed: observation.queue,
            download_loops: loop_conditions,
            health_warnings: observation.warnings,
            config_storage: config_storage_condition,
        },
        backup_status,
    )
    .await?;

    info!(%name, "reconciliation complete");

    let duration = start_time.elapsed().as_secs_f64();
    observe_reconcile_duration(app_type, duration);
    increment_reconcile_total(app_type, "success");

    // Update managed-apps gauge from informer cache
    let gauge_api = if let Some(ref ns) = ctx.watch_namespace {
        Api::<ServarrApp>::namespaced(client.clone(), ns)
    } else {
        Api::<ServarrApp>::all(client.clone())
    };
    update_managed_apps_gauge(&gauge_api).await;

    publish_reconcile_success(&recorder, &obj_ref, duration).await;

    // Use a short requeue interval when admin credential sync is still pending so
    // the operator retries quickly once the app finishes starting up.
    let requeue_secs = if admin_creds_pending { 30 } else { 300 };
    let requeue = Duration::from_secs(requeue_secs);
    let requeue = houndarr_bootstrap::requeue_after(
        requeue,
        [cleanuparr_bootstrap.retry, houndarr_bootstrap.retry],
    );
    Ok(Action::requeue(requeue))
}

/// Refresh the `servarr_operator_managed_apps` gauge from a fresh list of ServarrApps.
///
/// A failed list is not silently dropped (#751): it warns and increments
/// `servarr_operator_managed_apps_list_failures_total`, so a persistent failure -- an RBAC
/// change, an API server under pressure -- shows up in metrics instead of leaving the gauge
/// frozen at its last good value with nothing to say it stopped updating.
async fn update_managed_apps_gauge(gauge_api: &Api<ServarrApp>) {
    match gauge_api.list(&kube::api::ListParams::default()).await {
        Ok(app_list) => {
            let mut counts: std::collections::HashMap<(String, String), i64> =
                std::collections::HashMap::new();
            for a in &app_list.items {
                let key = (
                    a.spec.app.as_str().to_owned(),
                    a.namespace().unwrap_or_default(),
                );
                *counts.entry(key).or_default() += 1;
            }
            for ((t, n), count) in &counts {
                set_managed_apps(t, n, *count);
            }
        }
        Err(e) => {
            warn!(
                error = %kube_err_summary(&e),
                "failed to list ServarrApps for managed-apps gauge; gauge value is now stale"
            );
            increment_managed_apps_list_failure();
        }
    }
}

/// Create the API key Secret the first time `apiKeySecret` is reconciled.
///
/// A random 32-byte (64-char hex) key is generated and stored as `api-key`
/// in the Secret.  For .NET-based apps (Sonarr, Radarr, Lidarr, Prowlarr)
/// the deployment builder injects the value as the `APP__AUTH__APIKEY` env
/// var so the app uses the operator-managed key from first startup.
///
/// The Secret is owned by the ServarrApp so it is garbage-collected when the
/// ServarrApp is deleted.  An existing Secret is never touched.
async fn ensure_api_key_secret(client: &Client, app: &ServarrApp) -> Result<(), Error> {
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let ns = ns.as_str();
    // Cleanuparr generates its own key, so a random key made here never works. With
    // adminCredentials, the bootstrap writes the key Secret after Cleanuparr returns its key (#785).
    if matches!(app.spec.app, AppType::Cleanuparr) && app.spec.admin_credentials.is_some() {
        return Ok(());
    }
    // For Bazarr, the operator always manages the API key secret using a
    // deterministic name (<app-name>-api-key), regardless of apiKeySecret spec.
    let (secret_name, is_bazarr) = if matches!(app.spec.app, AppType::Bazarr) {
        (servarr_resources::common::child_name(app, "api-key"), true)
    } else {
        match app.spec.api_key_secret.as_deref() {
            Some(s) => (s.to_string(), false),
            None => return Ok(()),
        }
    };

    let secret_api = Api::<Secret>::namespaced(client.clone(), ns);

    // Only create if the Secret does not already exist.
    match secret_api.get(&secret_name).await {
        Ok(_) => return Ok(()),
        Err(e) if servarr_api::k8s::is_kube_not_found(&e) => {}
        Err(e) => return Err(Error::Kube(e)),
    }

    use rand::distr::SampleString as _;
    let key = rand::distr::Alphanumeric.sample_string(&mut rand::rng(), 32);

    let secret = if is_bazarr {
        // Build the secret directly — child_name-based, not tied to api_key_secret field.
        Secret {
            metadata: servarr_resources::common::metadata(app, "api-key"),
            string_data: Some(std::collections::BTreeMap::from([("api-key".into(), key)])),
            type_: Some("Opaque".into()),
            ..Default::default()
        }
    } else if let Some(s) = servarr_resources::secret::build_api_key(app, &key) {
        s
    } else {
        return Ok(());
    };

    info!(name = %app.name_any(), secret = %secret_name, "creating api-key secret");
    secret_api
        .create(&PostParams::default(), &secret)
        .await
        .map_err(Error::Kube)?;

    Ok(())
}

/// Patch a SHA-256 checksum of the admin credentials onto the pod template annotation.
///
/// When the referenced Secret rotates, the annotation changes, which causes
/// Kubernetes to perform a rolling update of the Deployment so pods restart
/// with the new `secretKeyRef` env var values.
async fn patch_admin_credentials_checksum(
    client: &Client,
    app: &ServarrApp,
    secret_name: &str,
) -> Result<(), Error> {
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let ns = ns.as_str();
    use sha2::{Digest, Sha256};

    // Fetch Secret metadata to get resourceVersion (changes on every update).
    // Hash the resourceVersion instead of credentials to avoid leaking
    // a crackable, offline-attackable fingerprint of the secret value.
    let secret_api = Api::<Secret>::namespaced(client.clone(), ns);
    let secret = match secret_api.get(secret_name).await {
        Ok(s) => s,
        Err(e) => {
            warn!(
                app = %app.name_any(),
                secret = %secret_name,
                error = %kube_err_summary(&e),
                "admin-credentials: failed to fetch secret for checksum"
            );
            return Ok(());
        }
    };

    let resource_version = match secret.metadata.resource_version {
        Some(rv) => rv,
        None => {
            warn!(
                app = %app.name_any(),
                secret = %secret_name,
                "admin-credentials: Secret missing resourceVersion"
            );
            return Ok(());
        }
    };

    let mut hasher = Sha256::new();
    hasher.update(resource_version.as_bytes());
    let checksum = hex::encode(hasher.finalize());

    let name = app.name_any();
    let deploy_api = Api::<Deployment>::namespaced(client.clone(), ns);
    // Use a separate field manager so this annotation does not conflict with
    // the main SSA apply (FIELD_MANAGER), which would strip it on the next cycle.
    let pp = PatchParams::apply("servarr-operator/admin-credentials").force();
    let patch = serde_json::json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": { "name": name },
        "spec": {
            "template": {
                "metadata": {
                    "annotations": {
                        "servarr.dev/admin-credentials-checksum": checksum
                    }
                }
            }
        }
    });
    deploy_api
        .patch(&name, &pp, &Patch::Apply(patch))
        .await
        .map_err(Error::Kube)?;

    Ok(())
}

/// Sync admin credentials to apps that support live credential updates.
///
/// Servarr v3 apps (Sonarr/Radarr/Lidarr/Prowlarr) receive credentials via env
/// vars at startup — handled by the deployment builder and checksum annotation.
/// This function handles the remaining apps via their respective APIs.
///
/// This is idempotent and safe to call on every reconcile cycle.
async fn sync_admin_credentials(
    client: &Client,
    app: &ServarrApp,
    base_url_override: Option<&str>,
    transmission_access: Option<&Result<TransmissionAccess, String>>,
    servarr_access: Option<&ServarrAccess>,
) -> Option<Condition> {
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let ns = ns.as_str();
    let ac = app.spec.admin_credentials.as_ref()?;
    let now = chrono_now();

    // #517: the Transmission check runs on each reconcile. A time limit on it would hide a
    // pod restart that brought the daemon back without authentication.

    let username = match servarr_api::read_secret_key(client, ns, &ac.secret_name, "username").await
    {
        Ok(v) => v,
        Err(e) => {
            warn!(
                app = %app.name_any(), error = %e.log_summary(),
                "admin-credentials: failed to read username"
            );
            return Some(Condition {
                condition_type: condition_types::ADMIN_CREDENTIALS_CONFIGURED.to_string(),
                status: "Unknown".to_string(),
                reason: "SecretReadError".to_string(),
                message: e.public_summary(),
                last_transition_time: now,
            });
        }
    };
    let password = match servarr_api::read_secret_key(client, ns, &ac.secret_name, "password").await
    {
        Ok(v) => v,
        Err(e) => {
            warn!(
                app = %app.name_any(), error = %e.log_summary(),
                "admin-credentials: failed to read password"
            );
            return Some(Condition {
                condition_type: condition_types::ADMIN_CREDENTIALS_CONFIGURED.to_string(),
                status: "Unknown".to_string(),
                reason: "SecretReadError".to_string(),
                message: e.public_summary(),
                last_transition_time: now,
            });
        }
    };

    let app_name = servarr_resources::common::service_name(app);
    let defaults = match servarr_crds::AppDefaults::try_for_app(&app.spec.app) {
        Ok(d) => d,
        Err(e) => {
            warn!(app = %app.name_any(), error = %e, "sync_admin_credentials: failed to load app defaults");
            return Some(Condition {
                condition_type: condition_types::ADMIN_CREDENTIALS_CONFIGURED.to_string(),
                status: "Unknown".to_string(),
                reason: "DefaultsLoadError".to_string(),
                message: e.to_string(),
                last_transition_time: now,
            });
        }
    };
    let svc_spec = app.spec.service.as_ref().unwrap_or(&defaults.service);
    let port = svc_spec.ports.first().map(|p| p.port).unwrap_or(80);
    let base_url = base_url_override
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{app_name}.{ns}.svc:{port}"));

    let result: Result<(), String> = match app.spec.app {
        AppType::Sabnzbd => {
            let api_key = match sync_api_key(client, ns, app, servarr_access, &now).await {
                Ok(Some(k)) => k,
                Ok(None) => {
                    return Some(Condition::fail(
                        condition_types::ADMIN_CREDENTIALS_CONFIGURED,
                        "NoApiKey",
                        TenantSafeMessage::new(
                            "SABnzbd credential sync requires apiKeySecret to be set",
                        ),
                        &now,
                    ));
                }
                Err(cond) => return Some(cond),
            };
            match servarr_api::SabnzbdClient::new(&base_url, &api_key) {
                Ok(c) => c
                    .set_credentials(&username, &password)
                    .await
                    .map_err(|e| e.log_summary()),
                Err(e) => Err(e.log_summary()),
            }
        }
        AppType::Transmission => {
            rpc_auth::verify_credentials(transmission_access, &base_url, &username, &password).await
        }
        AppType::Jellyfin => match servarr_api::JellyfinClient::new(&base_url) {
            Ok(c) => c
                .configure_admin(&username, &password)
                .await
                .map_err(|e| e.log_summary()),
            Err(e) => Err(e.log_summary()),
        },
        AppType::Tautulli => match servarr_api::TautulliClient::new(&base_url) {
            Ok(c) => c
                .set_credentials(&username, &password)
                .await
                .map_err(|e| e.log_summary()),
            Err(e) => Err(e.log_summary()),
        },
        AppType::Seerr => {
            let api_key = match sync_api_key(client, ns, app, servarr_access, &now).await {
                Ok(Some(k)) => k,
                Ok(None) => {
                    return Some(Condition::fail(
                        condition_types::ADMIN_CREDENTIALS_CONFIGURED,
                        "NoApiKey",
                        TenantSafeMessage::new(
                            "Seerr credential sync requires apiKeySecret to be set",
                        ),
                        &now,
                    ));
                }
                Err(cond) => return Some(cond),
            };
            let c = servarr_api::SeerrClient::new(&base_url, &api_key);
            c.setup_local_auth(&username, &password)
                .await
                .map_err(|e| e.log_summary())
        }
        AppType::Sonarr | AppType::Radarr | AppType::Lidarr | AppType::Prowlarr => {
            let api_key = match sync_api_key(client, ns, app, servarr_access, &now).await {
                Ok(Some(k)) => k,
                Ok(None) => String::new(),
                Err(cond) => return Some(cond),
            };
            let app_kind = app_type_to_kind(&app.spec.app)?;
            match servarr_api::ServarrClient::new(&base_url, &api_key, app_kind) {
                Ok(c) => match c.configure_admin(&username, &password).await {
                    Ok(()) => Ok(()),
                    Err(servarr_api::ApiError::ApiResponse { status: 401, .. }) => {
                        // Auth is already enabled and we have no valid API key to reach it.
                        // This can happen if the pod started with stale auth env vars or was
                        // configured out-of-band.  Leave the condition unchanged; the operator
                        // will retry on the next reconcile (triggered by pod/Deployment events).
                        warn!(app = %app.name_any(), "admin-credentials: configure_admin returned 401 — auth already active, no api key");
                        return None;
                    }
                    Err(e) => Err(e.log_summary()),
                },
                Err(e) => Err(e.log_summary()),
            }
        }
        AppType::Bazarr => {
            // Read the operator-managed API key for Bazarr
            let api_key_secret = servarr_resources::common::child_name(app, "api-key");
            let api_key = match servarr_api::read_secret_key(client, ns, &api_key_secret, "api-key")
                .await
            {
                Ok(k) => k,
                Err(e) => {
                    return Some(Condition {
                        condition_type: condition_types::ADMIN_CREDENTIALS_CONFIGURED.to_string(),
                        status: "Unknown".to_string(),
                        reason: "ApiKeyReadError".to_string(),
                        message: e.public_summary(),
                        last_transition_time: now,
                    });
                }
            };
            match servarr_api::BazarrClient::new(&base_url, &api_key) {
                Ok(c) => {
                    let password_md5 = format!("{:x}", md5::compute(password.as_bytes()));
                    c.set_credentials(&username, &password_md5)
                        .await
                        .map_err(|e| e.log_summary())
                }
                Err(e) => Err(e.log_summary()),
            }
        }
        // Plex: uses plex.tv account auth, not configurable via operator
        // Maintainerr, Cleanuparr, Houndarr: no admin-credential API exposed (Cleanuparr/
        // Houndarr sync *arr instances, not admin logins; Houndarr logs in with its own
        // separate houndarrSync.adminCredentialsSecret, not this generic mechanism)
        // Unpackerr: config-file driven, no live API at all
        _ => return None,
    };

    Some(match result {
        Ok(()) => Condition::ok(
            condition_types::ADMIN_CREDENTIALS_CONFIGURED,
            "Configured",
            TenantSafeMessage::new("Admin credentials applied successfully"),
            &now,
        ),
        Err(ref msg) => {
            warn!(app = %app.name_any(), error = %msg, "admin-credentials: sync failed");
            Condition::fail(
                condition_types::ADMIN_CREDENTIALS_CONFIGURED,
                "SyncFailed",
                // msg is already sanitizer output (.log_summary() / .public_summary()) from
                // the match arms above, not a raw untrusted string -- category (c) of
                // TenantSafeMessage::new's contract.
                TenantSafeMessage::new(msg.as_str()),
                &now,
            )
        }
    })
}

/// Resolve the API key for a `sync_admin_credentials` arm that authenticates with one
/// (Sabnzbd, Seerr, the *arr family). Prefers the per-reconcile shared resolution (#525);
/// falls back to a direct Secret read when none was passed, so a caller that did not resolve
/// it still gets the pre-#525 behavior. Returns `Ok(Some(key))` on success, `Ok(None)` when
/// `apiKeySecret` is unset — the caller applies its own unset policy (an empty key for the *arr
/// family, a `NoApiKey` failure for SABnzbd/Seerr) — or `Err(cond)` with the shared
/// `ApiKeyReadError` Condition when the Secret read failed.
async fn sync_api_key(
    client: &Client,
    ns: &str,
    app: &ServarrApp,
    servarr_access: Option<&ServarrAccess>,
    now: &str,
) -> Result<Option<String>, Condition> {
    if let Some(access) = servarr_access {
        if let Some((public, _log)) = access.secret_read_error() {
            return Err(Condition {
                condition_type: condition_types::ADMIN_CREDENTIALS_CONFIGURED.to_string(),
                status: "Unknown".to_string(),
                reason: "ApiKeyReadError".to_string(),
                message: public.to_string(),
                last_transition_time: now.to_string(),
            });
        }
        return Ok(access.api_key().map(str::to_string));
    }
    // No shared resolution: fall back to a direct read (pre-#525 behavior).
    let Some(secret_name) = app.spec.api_key_secret.as_deref() else {
        return Ok(None);
    };
    match servarr_api::read_secret_key(client, ns, secret_name, "api-key").await {
        Ok(k) => Ok(Some(k)),
        Err(e) => Err(Condition {
            condition_type: condition_types::ADMIN_CREDENTIALS_CONFIGURED.to_string(),
            status: "Unknown".to_string(),
            reason: "ApiKeyReadError".to_string(),
            message: e.public_summary(),
            last_transition_time: now.to_string(),
        }),
    }
}

/// Choose the Transmission client for `sync_admin_credentials`'s 401→verify fallback.
/// Reuses the shared per-reconcile client when it is authenticated (credential sync and the
/// health checks read the same adminCredentials secret, so its session-ID cache is already
/// warm), avoiding a redundant handshake; otherwise builds a fresh authenticated client from
/// the just-read credentials (#508).
fn transmission_verify_client(
    transmission_access: Option<&Result<TransmissionAccess, String>>,
    base_url: &str,
    username: &str,
    password: &str,
) -> Result<servarr_api::TransmissionClient, servarr_api::ApiError> {
    match transmission_access {
        Some(Ok(access)) if !access.credentials_incomplete => Ok(access.client.clone()),
        Some(Ok(_)) => {
            debug!("the shared Transmission client lacks a credential, so a new one is built");
            new_transmission_client(base_url, username, password)
        }
        Some(Err(error)) => {
            debug!(%error, "no shared Transmission client, so a new one is built");
            new_transmission_client(base_url, username, password)
        }
        None => new_transmission_client(base_url, username, password),
    }
}

fn new_transmission_client(
    base_url: &str,
    username: &str,
    password: &str,
) -> Result<servarr_api::TransmissionClient, servarr_api::ApiError> {
    servarr_api::TransmissionClient::new(
        base_url,
        Some(&servarr_api::BasicCredentials::new(username, password)),
    )
}

/// Base URL for `app`'s in-cluster Service, honoring `spec.service`/the app-type default port.
/// `base_url_override` short-circuits this (tests point it at a wiremock server instead of an
/// unreachable in-cluster `.svc` DNS name).
fn resolve_service_base_url(
    app: &ServarrApp,
    ns: &str,
    base_url_override: Option<&str>,
) -> Result<String, String> {
    if let Some(u) = base_url_override {
        return Ok(u.to_string());
    }
    let app_name = servarr_resources::common::service_name(app);
    let defaults = servarr_crds::AppDefaults::try_for_app(&app.spec.app)?;
    let svc_spec = app.spec.service.as_ref().unwrap_or(&defaults.service);
    let port = svc_spec.ports.first().map(|p| p.port).unwrap_or(80);
    Ok(format!("http://{app_name}.{ns}.svc:{port}"))
}

/// Whether `app` is a Transmission app with `apiHealthCheck.enabled` set -- the gate shared by
/// `reconcile`'s `transmission_access` resolution and `check_download_client_health`.
fn transmission_health_check_enabled(app: &ServarrApp) -> bool {
    app.spec.app == AppType::Transmission
        && app
            .spec
            .api_health_check
            .as_ref()
            .is_some_and(|hc| hc.enabled)
}

/// Whether `reconcile` should resolve the shared Servarr-family api-key Secret (#525). True for
/// the app types whose `check_api_health` or `sync_admin_credentials` arm reads
/// `spec.apiKeySecret`, and only when at least one of those two consumers is active, so a
/// reconcile that needs no key does no Secret GET. Seerr is gated on `adminCredentials` alone:
/// its `check_api_health` has no api-key arm, so only credential sync reads its key.
fn servarr_api_key_needed(app: &ServarrApp) -> bool {
    let health_enabled = app
        .spec
        .api_health_check
        .as_ref()
        .is_some_and(|hc| hc.enabled);
    let admin_creds = app.spec.admin_credentials.is_some();
    match app.spec.app {
        AppType::Sonarr
        | AppType::Radarr
        | AppType::Lidarr
        | AppType::Prowlarr
        | AppType::Sabnzbd => health_enabled || admin_creds,
        AppType::Seerr => admin_creds,
        _ => false,
    }
}

/// `reconcile` only omits `transmission_access` when `apiHealthCheck.enabled` is false, but
/// both of its consumers below re-check that gate themselves before consulting it -- so this
/// message should never actually surface. Shared so the two defensive branches don't drift.
const TRANSMISSION_CLIENT_UNRESOLVED: &str =
    "Transmission client was not resolved for this reconcile";

/// Default for `apiHealthCheck.intervalSeconds` when omitted — matches the documented
/// contract "Defaults to 60" (#506).
const DEFAULT_HEALTH_CHECK_INTERVAL_SECONDS: u32 = 60;

/// Return the app's current status condition of `condition_type`, if any.
fn current_condition<'a>(app: &'a ServarrApp, condition_type: &str) -> Option<&'a Condition> {
    app.status.as_ref().and_then(|s| {
        s.conditions
            .iter()
            .find(|c| c.condition_type == condition_type)
    })
}

async fn check_api_health(
    client: &Client,
    app: &ServarrApp,
    base_url_override: Option<&str>,
    transmission_access: Option<&Result<TransmissionAccess, String>>,
    servarr_access: Option<&ServarrAccess>,
) -> (Option<Condition>, Option<Condition>) {
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let ns = ns.as_str();
    let health_check = match app.spec.api_health_check.as_ref() {
        Some(hc) if hc.enabled => hc,
        _ => return (None, None),
    };

    let now = chrono_now();

    // `intervalSeconds` throttle (#506): while the existing APP_HEALTHY condition is still
    // inside its poll window, skip the API probe entirely. The existing health AND update
    // conditions are kept frozen, so the throttle doesn't erase the update-available signal
    // from status between polls.
    let existing_health = current_condition(app, condition_types::APP_HEALTHY);
    // Read-only probe: fail_open so a corrupt timestamp still gets re-checked rather than
    // frozen (#519's fail-closed hardening only applies to the destructive path below).
    if is_health_poll_throttled(
        existing_health,
        health_check.interval_seconds,
        &now,
        CorruptTimestampPolicy::FailOpen,
    ) {
        // A skip is intentional (rate-limit window), but it must be observable — otherwise a
        // stale health status looks indistinguishable from a healthy app that's just idle.
        debug!(
            app = %app.name_any(),
            condition = condition_types::APP_HEALTHY,
            interval_seconds = health_check
                .interval_seconds
                .unwrap_or(DEFAULT_HEALTH_CHECK_INTERVAL_SECONDS),
            "api health poll throttled inside intervalSeconds window; keeping existing condition"
        );
        return (
            existing_health.cloned(),
            current_condition(app, condition_types::UPDATE_AVAILABLE).cloned(),
        );
    }

    let base_url = match resolve_service_base_url(app, ns, base_url_override) {
        Ok(u) => u,
        Err(e) => {
            warn!(error = %e, "check_api_health: failed to load app defaults");
            let cond = Condition {
                condition_type: condition_types::APP_HEALTHY.to_string(),
                status: "Unknown".to_string(),
                reason: "DefaultsLoadError".to_string(),
                message: e,
                last_transition_time: now,
            };
            return (Some(cond), None);
        }
    };

    use servarr_api::HealthCheck;
    let (healthy, update_cond): (Result<bool, String>, Option<Condition>) = match app.spec.app {
        AppType::Sonarr | AppType::Radarr | AppType::Lidarr | AppType::Prowlarr => {
            let Some(app_kind) = app_type_to_kind(&app.spec.app) else {
                return (None, None);
            };
            // These arms authenticate with an API key, so apiKeySecret is still required
            // here — unlike the Transmission/Jellyfin/Plex arms below, which depend only on
            // apiHealthCheck.enabled (#509). The key comes from the per-reconcile shared
            // resolution (#525); a missing resolution falls back to a direct read so a caller
            // that did not resolve it (tests) still gets the pre-#525 behavior.
            let api_key = match health_api_key(client, ns, app, servarr_access, &now).await {
                Ok(Some(k)) => k,
                Ok(None) => return (None, None),
                Err(cond) => return (Some(cond), None),
            };
            match servarr_api::ServarrClient::new(&base_url, &api_key, app_kind) {
                Ok(c) => {
                    let h = c.is_healthy().await.map_err(|e| {
                        let summary = e.log_summary();
                        warn!(app = %app.name_any(), error = %summary, "health check failed");
                        summary
                    });
                    let uc = check_update_available(&c, &now).await;
                    (h, uc)
                }
                Err(e) => {
                    let summary = e.log_summary();
                    warn!(
                        app = %app.name_any(),
                        error = %summary,
                        "failed to construct API client for health check"
                    );
                    (Err(summary), None)
                }
            }
        }
        AppType::Sabnzbd => {
            // SABnzbd also authenticates with an API key, so apiKeySecret is required here
            // too (#509). Shared resolution as above (#525).
            let api_key = match health_api_key(client, ns, app, servarr_access, &now).await {
                Ok(Some(k)) => k,
                Ok(None) => return (None, None),
                Err(cond) => return (Some(cond), None),
            };
            match servarr_api::SabnzbdClient::new(&base_url, &api_key) {
                Ok(c) => {
                    let h = c.is_healthy().await.map_err(|e| {
                        let summary = e.log_summary();
                        warn!(app = %app.name_any(), error = %summary, "health check failed");
                        summary
                    });
                    (h, None)
                }
                Err(e) => {
                    let summary = e.log_summary();
                    warn!(
                        app = %app.name_any(),
                        error = %summary,
                        "failed to construct API client for health check"
                    );
                    (Err(summary), None)
                }
            }
        }
        AppType::Transmission => match transmission_access {
            Some(Ok(access)) => {
                let h = access.client.is_healthy().await.map_err(|e| {
                    let summary = e.log_summary();
                    warn!(app = %app.name_any(), error = %summary, "health check failed");
                    summary
                });
                (h, None)
            }
            Some(Err(e)) => {
                warn!(app = %app.name_any(), error = %e,
                    "failed to construct API client for health check");
                (Err(e.clone()), None)
            }
            None => {
                warn!(app = %app.name_any(),
                    "failed to construct API client for health check: {TRANSMISSION_CLIENT_UNRESOLVED}");
                (Err(TRANSMISSION_CLIENT_UNRESOLVED.to_string()), None)
            }
        },
        AppType::Jellyfin => match servarr_api::JellyfinClient::new(&base_url) {
            Ok(c) => {
                let h = c.is_healthy().await.map_err(|e| {
                    let summary = e.log_summary();
                    warn!(app = %app.name_any(), error = %summary, "health check failed");
                    summary
                });
                (h, None)
            }
            Err(e) => {
                let summary = e.log_summary();
                warn!(
                    app = %app.name_any(),
                    error = %summary,
                    "failed to construct API client for health check"
                );
                (Err(summary), None)
            }
        },
        AppType::Plex => match servarr_api::PlexClient::new(&base_url) {
            Ok(c) => {
                let h = c.is_healthy().await.map_err(|e| {
                    let summary = e.log_summary();
                    warn!(app = %app.name_any(), error = %summary, "health check failed");
                    summary
                });
                (h, None)
            }
            Err(e) => {
                let summary = e.log_summary();
                warn!(
                    app = %app.name_any(),
                    error = %summary,
                    "failed to construct API client for health check"
                );
                (Err(summary), None)
            }
        },
        _ => return (None, None),
    };

    let unused_credentials = match transmission_access {
        Some(Ok(access)) if app.spec.app == AppType::Transmission => {
            access.credentials_error.as_deref()
        }
        _ => None,
    };
    let mut health_cond = match healthy {
        Ok(true) => Condition::ok(
            condition_types::APP_HEALTHY,
            "Healthy",
            TenantSafeMessage::new("API responded healthy"),
            &now,
        ),
        Ok(false) => Condition::fail(
            condition_types::APP_HEALTHY,
            "Unhealthy",
            TenantSafeMessage::new("API responded unhealthy"),
            &now,
        ),
        Err(msg) => Condition {
            condition_type: condition_types::APP_HEALTHY.to_string(),
            status: "Unknown".to_string(),
            reason: "ApiError".to_string(),
            message: msg,
            last_transition_time: now,
        },
    };
    if let Some(cause) = unused_credentials {
        health_cond.message = format!(
            "{}. The probe ran without the admin credentials: {cause}",
            health_cond.message
        );
    }

    (Some(health_cond), update_cond)
}

/// Resolve the API key for the health-check arms that authenticate with one (Sonarr/Radarr/
/// Lidarr/Prowlarr/Sabnzbd). Prefers the per-reconcile shared resolution (#525); falls back to
/// a direct Secret read when no shared resolution was passed, so a caller that did not resolve
/// it still gets the pre-#525 behavior. Returns `Ok(Some(key))` on success, `Ok(None)` when no
/// apiKeySecret is configured (caller reports no health condition, preserving the pre-#509
/// behavior for these app types), or `Err(cond)` when the Secret read failed (caller reports
/// an Unknown APP_HEALTHY condition).
async fn health_api_key(
    client: &Client,
    ns: &str,
    app: &ServarrApp,
    servarr_access: Option<&ServarrAccess>,
    now: &str,
) -> Result<Option<String>, Condition> {
    if let Some(access) = servarr_access {
        if let Some((public, log)) = access.secret_read_error() {
            warn!(error = %log, "failed to read API key secret");
            return Err(Condition {
                condition_type: condition_types::APP_HEALTHY.to_string(),
                status: "Unknown".to_string(),
                reason: "SecretReadError".to_string(),
                message: public.to_string(),
                last_transition_time: now.to_string(),
            });
        }
        return match access.api_key() {
            Some(k) => Ok(Some(k.to_string())),
            None => {
                // Reachable only when apiHealthCheck.enabled is set (check_api_health gates on
                // it), so the probe is silently skipped due to a config gap. Surface it: an
                // enabled health check that can never authenticate is a misconfiguration, not
                // an idle app.
                warn!(
                    app = %app.name_any(),
                    "apiHealthCheck is enabled but apiKeySecret is unset; skipping the API health probe"
                );
                Ok(None)
            }
        };
    }
    // No shared resolution: fall back to a direct read (pre-#525 behavior).
    let Some(secret_name) = app.spec.api_key_secret.as_deref() else {
        warn!(
            app = %app.name_any(),
            "apiHealthCheck is enabled but apiKeySecret is unset; skipping the API health probe"
        );
        return Ok(None);
    };
    match servarr_api::read_secret_key(client, ns, secret_name, "api-key").await {
        Ok(k) => Ok(Some(k)),
        Err(e) => {
            warn!(error = %e.log_summary(), "failed to read API key secret");
            Err(Condition {
                condition_type: condition_types::APP_HEALTHY.to_string(),
                status: "Unknown".to_string(),
                reason: "SecretReadError".to_string(),
                message: e.public_summary(),
                last_transition_time: now.to_string(),
            })
        }
    }
}

async fn check_update_available(
    client: &servarr_api::ServarrClient,
    now: &str,
) -> Option<Condition> {
    let updates = match client.updates().await {
        Ok(u) => u,
        Err(e) => {
            tracing::debug!(error = %e.log_summary(), "failed to fetch updates, skipping update condition");
            return None;
        }
    };

    let available = updates.iter().find(|u| !u.installed && u.installable);
    Some(match available {
        Some(update) => Condition::ok(
            condition_types::UPDATE_AVAILABLE,
            "UpdateAvailable",
            // `update.version` is a field of the app's /api/v3/update response body, so it is
            // external input, not operator text and not tenant-owned. It reaches this
            // tenant-visible Condition only as sanitizer output -- category (c) of the
            // TenantSafeMessage::new contract. An oversized or unusable value drops the
            // version number rather than the whole condition. (#744)
            TenantSafeMessage::new(
                match servarr_api::servarr_v3::version_public_summary(&update.version) {
                    Some(version) => format!("Version {version} is available"),
                    None => "A new version is available".to_string(),
                },
            ),
            now,
        ),
        None => Condition::fail(
            condition_types::UPDATE_AVAILABLE,
            "UpToDate",
            TenantSafeMessage::new("Running latest version"),
            now,
        ),
    })
}

struct StatusConditions {
    health: Option<Condition>,
    update: Option<Condition>,
    admin_creds: Option<Condition>,
    /// Bazarr cross-app sync result (only set for Bazarr apps with sync enabled).
    bazarr_sync: Option<Condition>,
    /// Subgen → Jellyfin sync result (only set for Subgen apps with sync enabled).
    subgen_sync: Option<Condition>,
    /// Prowlarr cross-app sync result (only set for Prowlarr apps with sync enabled).
    prowlarr_sync: Option<Condition>,
    /// Seerr cross-app sync result (only set for Seerr apps with sync enabled).
    seerr_sync: Option<Condition>,
    /// Maintainerr cross-app sync result (only set for Maintainerr apps with sync enabled).
    maintainerr_sync: Option<Condition>,
    /// Cleanuparr cross-app sync result (only set for Cleanuparr apps with sync enabled).
    cleanuparr_sync: Option<Condition>,
    /// Cleanuparr account bootstrap result (only set when `adminCredentials` is set, #785).
    cleanuparr_bootstrap: Option<Condition>,
    /// Cleanuparr feature settings result (only set with `appConfig.cleanuparr`, #792).
    cleanuparr_config: Option<Condition>,
    /// Houndarr cross-app sync result, plus the adoption report (only set for
    /// Houndarr apps with sync enabled). The sync condition comes first; the
    /// `ExistingRegistrationUnmanaged` condition follows when instances stay
    /// unmanaged (#924).
    houndarr_sync: Vec<Condition>,
    /// Houndarr account bootstrap result (only set when `adminCredentials` is set, #786).
    houndarr_bootstrap: Option<Condition>,
    /// Backup restore result (only set when a restore was attempted this reconcile).
    restore: Option<Condition>,
    /// Download-client data health (only set for Transmission apps with health checking
    /// enabled — see [`check_download_client_health`]).
    download_data: Option<Condition>,
    /// Whether a peer blocklist sits behind a Gateway (#873).
    peer_check: PeerCheck,
    queue_observed: Option<Condition>,
    download_loops: Vec<Condition>,
    health_warnings: Option<u32>,
    /// Config-claim storage resolution (only set for apps with a protected config claim,
    /// #820).
    config_storage: Option<Condition>,
    rpc_auth: Option<Condition>,
    transmission_settings: Option<Condition>,
}

/// The condition vocabulary for a reconcile sub-step: the type plus the
/// reason/message strings for both outcomes and the failure log line. Grouping
/// them keeps [`result_to_condition`] within the positional-arg budget. (#15)
struct ConditionSpec<'a> {
    condition_type: &'a str,
    ok_reason: &'a str,
    /// Owned [`TenantSafeMessage`], not a `&str`, so each construction site must make its own
    /// explicit sanitizer call (#709). A `&str` field would turn [`result_to_condition`] into a
    /// single unreviewable escape hatch for every caller.
    ok_message: TenantSafeMessage,
    fail_reason: &'a str,
    fail_log: &'a str,
}

/// Turn a reconcile sub-step `Result` into a status [`Condition`]: success
/// yields an `ok` condition, failure yields a `fail` condition carrying the
/// sanitized [`TenantSafeMessage`] and emits a `warn!` keyed on `name`. (#15)
///
/// The generic error must convert into a [`TenantSafeMessage`], so only
/// sanitizer output can ever reach the tenant-visible Condition message.
fn result_to_condition<E: Into<TenantSafeMessage>>(
    result: Result<(), E>,
    spec: ConditionSpec<'_>,
    name: &str,
    now: &str,
) -> Condition {
    match result {
        Ok(()) => Condition::ok(spec.condition_type, spec.ok_reason, spec.ok_message, now),
        Err(e) => {
            let msg: TenantSafeMessage = e.into();
            warn!(%name, error = %msg, "{}", spec.fail_log);
            Condition::fail(spec.condition_type, spec.fail_reason, msg, now)
        }
    }
}

async fn update_status(
    client: &Client,
    app: &ServarrApp,
    conditions: StatusConditions,
    backup_status: Option<servarr_crds::BackupStatus>,
) -> Result<(), Error> {
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let ns = ns.as_str();
    let name = app.name_any();
    let name = name.as_str();
    let StatusConditions {
        health: health_condition,
        update: update_condition,
        admin_creds: admin_creds_condition,
        bazarr_sync: bazarr_sync_condition,
        subgen_sync: subgen_sync_condition,
        prowlarr_sync: prowlarr_sync_condition,
        seerr_sync: seerr_sync_condition,
        maintainerr_sync: maintainerr_sync_condition,
        cleanuparr_sync: cleanuparr_sync_condition,
        cleanuparr_bootstrap: cleanuparr_bootstrap_condition,
        cleanuparr_config: cleanuparr_config_condition,
        houndarr_sync: houndarr_sync_condition,
        houndarr_bootstrap: houndarr_bootstrap_condition,
        restore: restore_condition,
        download_data: download_data_condition,
        peer_check,
        queue_observed,
        download_loops,
        health_warnings,
        config_storage: config_storage_condition,
        rpc_auth,
        transmission_settings,
    } = conditions;
    let deploy_api = Api::<Deployment>::namespaced(client.clone(), ns);
    let (ready, ready_replicas) = match deploy_api.get(name).await {
        Ok(deploy) => {
            let replicas = deploy
                .status
                .as_ref()
                .and_then(|s| s.ready_replicas)
                .unwrap_or(0);
            (replicas > 0, replicas)
        }
        Err(e) => {
            warn!(%name, error = %kube_err_summary(&e), "failed to get Deployment for status check, reporting not-ready");
            (false, 0)
        }
    };

    let generation = app.metadata.generation.unwrap_or(0);
    let now = chrono_now();
    let mut status = ServarrAppStatus {
        ready,
        ready_replicas,
        observed_generation: generation,
        conditions: Vec::new(),
        backup_status,
        health_warning_count: health_warnings,
    };

    // DeploymentReady
    if ready {
        status.set_condition(Condition::ok(
            condition_types::DEPLOYMENT_READY,
            "ReplicasAvailable",
            TenantSafeMessage::new(format!("{ready_replicas} replica(s) ready")),
            &now,
        ));
    } else {
        status.set_condition(Condition::fail(
            condition_types::DEPLOYMENT_READY,
            "ReplicasUnavailable",
            TenantSafeMessage::new(format!("{ready_replicas} replica(s) ready")),
            &now,
        ));
    }

    // ServiceReady — we just applied it, so mark true
    status.set_condition(Condition::ok(
        condition_types::SERVICE_READY,
        "Applied",
        TenantSafeMessage::new("Service applied"),
        &now,
    ));

    // ConfigStorageReady — only for apps that own a protected config claim (#820).
    if let Some(cond) = config_storage_condition {
        status.set_condition(cond);
    }

    // Progressing is false now (reconcile completed)
    status.set_condition(Condition::fail(
        condition_types::PROGRESSING,
        "ReconcileComplete",
        TenantSafeMessage::new("Reconciliation finished"),
        &now,
    ));

    // Overall Ready
    status.set_condition(if ready {
        Condition::ok(
            condition_types::READY,
            "DeploymentReady",
            TenantSafeMessage::new(format!("{ready_replicas} replica(s) ready")),
            &now,
        )
    } else {
        Condition::fail(
            condition_types::READY,
            "DeploymentNotReady",
            TenantSafeMessage::new(format!("{ready_replicas} replica(s) ready")),
            &now,
        )
    });

    status.set_condition(peer_blocklist::degraded_condition(
        ready,
        ready_replicas,
        &peer_check,
        &now,
    ));

    // Optional sub-step conditions, applied in a stable order. Each is present
    // only when its reconcile sub-step ran (API health, update check, admin
    // creds, cross-app sync, restore). (#15)
    let bootstraps = [
        &cleanuparr_bootstrap_condition,
        &houndarr_bootstrap_condition,
    ];
    let admin_account = admin_account::verified_condition(app, bootstraps, &now);
    for cond in [
        admin_account,
        rpc_auth,
        transmission_settings,
        health_condition,
        update_condition,
        admin_creds_condition,
        bazarr_sync_condition,
        subgen_sync_condition,
        prowlarr_sync_condition,
        seerr_sync_condition,
        maintainerr_sync_condition,
        cleanuparr_sync_condition,
        cleanuparr_bootstrap_condition,
        cleanuparr_config_condition,
        houndarr_bootstrap_condition,
        restore_condition,
        download_data_condition,
        queue_observed,
    ]
    .into_iter()
    .flatten()
    .chain(houndarr_sync_condition)
    .chain(download_loops)
    {
        status.set_condition(cond);
    }

    let status_patch = serde_json::json!({
        "apiVersion": "servarr.dev/v1alpha1",
        "kind": "ServarrApp",
        "status": status,
    });

    let apps = Api::<ServarrApp>::namespaced(client.clone(), ns);
    apps.patch_status(
        name,
        &PatchParams::apply(FIELD_MANAGER).force(),
        &Patch::Apply(status_patch),
    )
    .await
    .map_err(Error::Kube)?;

    Ok(())
}

pub fn error_policy(app: Arc<ServarrApp>, error: &Error, ctx: Arc<Context>) -> Action {
    let app_type = app.spec.app.as_str();
    increment_reconcile_total(app_type, "error");
    warn!(error = %error, "reconciliation failed, requeuing");

    let recorder = Recorder::new(ctx.client.clone(), ctx.reporter.clone());
    let obj_ref = app.object_ref(&());
    // The Event note is tenant-visible (readable via `kubectl get events` in the app's
    // namespace), so it must go through the stricter public_summary(), not the plain Display.
    let event_msg = TenantSafeMessage::new(error.public_summary());
    // Tracked, not a bare detached spawn (#752): a detached task can be dropped mid-flight if
    // the runtime shuts down before it is polled, which would also skip the failure-metric
    // increment that lives inside `publish_event`. `ctx.event_publish_tasks` is drained on
    // shutdown in `run()` so this publish gets to finish first.
    ctx.event_publish_tasks.spawn(async move {
        publish_event(
            &recorder,
            &obj_ref,
            TenantEvent {
                type_: EventType::Warning,
                reason: "ReconcileError",
                note: event_msg,
                action: "Reconcile",
            },
        )
        .await;
    });

    Action::requeue(Duration::from_secs(60))
}

async fn maybe_run_backup(
    client: &Client,
    app: &ServarrApp,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    base_url_override: Option<&str>,
) -> Option<servarr_crds::BackupStatus> {
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let ns = ns.as_str();
    let backup_spec = app.spec.backup.as_ref()?;
    if !backup_spec.enabled || backup_spec.schedule.trim().is_empty() {
        return None;
    }

    let secret_name = app.spec.api_key_secret.as_deref()?;
    let api_key = match servarr_api::read_secret_key(client, ns, secret_name, "api-key").await {
        Ok(k) => k,
        Err(e) => {
            warn!(error = %e.log_summary(), "backup: failed to read API key");
            // status.backupStatus.lastBackupResult is tenant-visible, so it must go through
            // the stricter public_summary(), not the plain Display.
            let result = format!("secret read error: {}", e.public_summary());
            return Some(backup_pending::status_with_result(app, result));
        }
    };

    // Only Servarr v3 apps support backup API
    if !matches!(
        app.spec.app,
        AppType::Sonarr | AppType::Radarr | AppType::Lidarr | AppType::Prowlarr
    ) {
        return None;
    }

    // A backup that the app still ran at the end of the last reconcile has no result yet.
    if let Some(status) =
        backup_pending::resume(app, &api_key, base_url_override, recorder, obj_ref).await
    {
        return Some(status);
    }

    // Check if backup is due based on cron schedule.
    let schedule_expr = normalize_backup_schedule(&backup_spec.schedule);
    let schedule = match cron::Schedule::from_str(&schedule_expr) {
        Ok(s) => s,
        Err(e) => {
            warn!(error = %e, schedule = %backup_spec.schedule, "invalid cron schedule");
            // The cron crate's error text isn't something this codebase
            // audits for safety to surface verbatim — the full detail stays
            // in the structured warn! above; the user-facing Event/status
            // only echoes their own schedule string back (#398). Truncated:
            // the Events API rejects a note over 1024 chars, and an
            // arbitrarily long spec.backup.schedule would otherwise inflate
            // both the Event and the status patch on every reconcile.
            let schedule_display: String = backup_spec.schedule.trim().chars().take(64).collect();
            publish_event(
                recorder,
                obj_ref,
                TenantEvent {
                    type_: EventType::Warning,
                    reason: "InvalidBackupSchedule",
                    note: TenantSafeMessage::new(format!(
                        "Invalid backup schedule '{schedule_display}': not a valid cron expression"
                    )),
                    action: "Backup",
                },
            )
            .await;
            let result =
                format!("invalid schedule: '{schedule_display}' is not a valid cron expression");
            return Some(backup_pending::status_with_result(app, result));
        }
    };

    use chrono::Utc;
    let now = Utc::now();

    // Check last backup time from existing status
    let mut backup_time_corrupted = false;
    let last_backup = app
        .status
        .as_ref()
        .and_then(|s| s.backup_status.as_ref())
        .and_then(|bs| bs.last_backup_time.as_deref())
        .and_then(|t| match t.parse::<chrono::DateTime<Utc>>() {
            Ok(dt) => Some(dt),
            Err(e) => {
                warn!(last_backup_time = %t, error = %e, "failed to parse last_backup_time, treating as never backed up");
                backup_time_corrupted = true;
                None
            }
        });

    let is_due = match last_backup {
        Some(last) => schedule.after(&last).take(1).any(|next| next <= now),
        None => true, // Never backed up, do it now
    };

    if !is_due {
        // Return existing status unchanged
        return app.status.as_ref().and_then(|s| s.backup_status.clone());
    }

    let base_url = backup_pending::base_url(app, base_url_override)?;

    let app_kind = app_type_to_kind(&app.spec.app)?;
    // Safe as-is: `ServarrClient::new` builds the client but never sends a request, so it can
    // never return the response-body-derived `ApiResponse` variant; `{e}` here never echoes
    // external content.
    let api_client = match servarr_api::ServarrClient::new(&base_url, &api_key, app_kind) {
        Ok(c) => c,
        Err(e) => {
            return Some(backup_pending::status_with_result(
                app,
                format!("client error: {e}"),
            ));
        }
    };

    let trigger = backup_run::Trigger {
        time_corrupted: backup_time_corrupted,
        had_previous: last_backup.is_some(),
        retention: backup_spec.retention_count,
    };
    Some(backup_run::run(&api_client, app, &trigger, recorder, obj_ref).await)
}

/// Attempt a backup restore for `app`.
///
/// Returns `Ok(())` when the restore completed and the annotation was removed.
/// Returns `Err` when any step fails; scale-up is always attempted before returning
/// the error so the deployment is not left at zero replicas.
///
/// # Errors
///
/// Returns `Err` on scale-down failure, API key read failure, client creation failure,
/// restore API failure, or annotation removal failure (annotation removal failure in
/// particular is returned as an error so the caller can surface it as a status condition,
/// which prevents the silent re-trigger loop caused by the annotation remaining).
async fn maybe_restore_backup(
    client: &Client,
    app: &ServarrApp,
    restore_id: &str,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    base_url_override: Option<&str>,
) -> Result<(), TenantSafeMessage> {
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let ns = ns.as_str();
    let name = app.name_any();
    let name = name.as_str();
    // Only Servarr v3 apps support backup/restore API
    if !matches!(
        app.spec.app,
        AppType::Sonarr | AppType::Radarr | AppType::Lidarr | AppType::Prowlarr
    ) {
        warn!(%name, app_type = ?app.spec.app, "restore-from annotation set on unsupported app type, ignoring");
        return Ok(());
    }

    let backup_id: i64 = restore_id.parse().map_err(|_| {
        TenantSafeMessage::new(format!(
            "invalid restore-from value {restore_id:?}: expected integer backup ID"
        ))
    })?;

    info!(%name, backup_id, "restore-from-backup triggered");

    let deploy_api = Api::<Deployment>::namespaced(client.clone(), ns);

    // Step 1: Scale deployment to 0
    publish_event(
        recorder,
        obj_ref,
        TenantEvent {
            type_: EventType::Normal,
            reason: "RestoreStarted",
            note: TenantSafeMessage::new(format!(
                "Scaling down for restore from backup {backup_id}"
            )),
            action: "Restore",
        },
    )
    .await;

    // Step 1: Scale deployment to 0 and wait for pods to terminate.
    // Captured as a Result so scale-up (Step 3) always runs even if this fails.
    let scale_down_outcome: Result<(), TenantSafeMessage> = async {
        let scale_down = serde_json::json!({
            "spec": { "replicas": 0 }
        });
        deploy_api
            .patch(name, &PatchParams::default(), &Patch::Merge(scale_down))
            .await
            .map_err(|e| {
                TenantSafeMessage::new(format!(
                    "failed to scale down for restore: {}",
                    kube_err_public_summary(&e)
                ))
            })?;

        // Wait for pods to terminate (poll for up to 60 seconds)
        for _ in 0..12 {
            tokio::time::sleep(Duration::from_secs(5)).await;
            match deploy_api.get(name).await {
                Ok(d) => {
                    let ready = d
                        .status
                        .as_ref()
                        .and_then(|s| s.ready_replicas)
                        .unwrap_or(0);
                    if ready == 0 {
                        break;
                    }
                }
                Err(e) => {
                    warn!(%name, error = %kube_err_summary(&e), "failed to check deployment status during restore");
                    break;
                }
            }
        }
        Ok(())
    }
    .await;

    // Step 2: Build API client and call restore; always attempt scale-up on failure.
    let restore_outcome = match scale_down_outcome {
        Ok(()) => try_restore(client, app, backup_id, recorder, obj_ref, base_url_override).await,
        Err(e) => {
            warn!(%name, error = %e, "scale-down for restore failed, skipping restore attempt");
            Err(e)
        }
    };

    // Step 3: Scale the deployment back up (always runs, even on restore failure).
    let scale_up = serde_json::json!({ "spec": { "replicas": 1 } });
    if let Err(se) = deploy_api
        .patch(name, &PatchParams::default(), &Patch::Merge(scale_up))
        .await
    {
        warn!(%name, error = %kube_err_summary(&se), "failed to scale back up after restore; deployment may be at zero replicas");
    }

    restore_outcome?;

    // Step 4: Remove the restore-from annotation to prevent re-triggering.
    // Return Err if removal fails so the status condition reflects the failure and
    // operators can diagnose the re-trigger loop.
    let servarr_api_resource = Api::<ServarrApp>::namespaced(client.clone(), ns);
    let remove_annotation = serde_json::json!({
        "metadata": {
            "annotations": {
                "servarr.dev/restore-from": null
            }
        }
    });
    servarr_api_resource
        .patch(
            name,
            &PatchParams::default(),
            &Patch::Merge(remove_annotation),
        )
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "restore succeeded but failed to remove annotation \
                 (will re-trigger on next reconcile): {}",
                kube_err_public_summary(&e)
            ))
        })?;

    Ok(())
}

/// Inner restore logic — performs the API call and fires events.
///
/// Separated from `maybe_restore_backup` so the outer function can unconditionally
/// attempt scale-up regardless of whether this returns `Ok` or `Err`.
async fn try_restore(
    client: &Client,
    app: &ServarrApp,
    backup_id: i64,
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    base_url_override: Option<&str>,
) -> Result<(), TenantSafeMessage> {
    let ns = app.namespace().unwrap_or_else(|| "default".into());
    let ns = ns.as_str();
    let name = app.name_any();
    let name = name.as_str();
    let secret_name =
        app.spec.api_key_secret.as_deref().ok_or_else(|| {
            TenantSafeMessage::new("no api_key_secret configured, cannot restore")
        })?;
    let api_key = servarr_api::read_secret_key(client, ns, secret_name, "api-key")
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to read API key for restore: {}",
                e.public_summary()
            ))
        })?;

    let app_name = servarr_resources::common::service_name(app);
    let defaults = servarr_crds::AppDefaults::try_for_app(&app.spec.app)
        .map_err(|e| TenantSafeMessage::new(format!("failed to load app defaults: {e}")))?;
    let svc_spec = app.spec.service.as_ref().unwrap_or(&defaults.service);
    let port = svc_spec.ports.first().map(|p| p.port).unwrap_or(80);
    let base_url = base_url_override
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{app_name}.{ns}.svc:{port}"));

    let Some(app_kind) = app_type_to_kind(&app.spec.app) else {
        return Err(TenantSafeMessage::new(format!(
            "restore: app type {:?} has no AppKind mapping",
            app.spec.app
        )));
    };

    // `ServarrClient::new` can fail with any `ApiError` variant (an invalid base URL, an
    // API-key charset rejection, a client-build transport error); `log_summary()` drops any
    // echoed input so the tenant-facing message never carries external content.
    let servarr_client =
        servarr_api::ServarrClient::new(&base_url, &api_key, app_kind).map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to create API client for restore: {}",
                e.log_summary()
            ))
        })?;

    match servarr_client.restore_backup(backup_id).await {
        Ok(()) => {
            info!(%name, backup_id, "restore completed successfully");
            increment_backup_operations(app.spec.app.as_str(), "restore", "success");
            publish_event(
                recorder,
                obj_ref,
                TenantEvent {
                    type_: EventType::Normal,
                    reason: "RestoreComplete",
                    note: TenantSafeMessage::new(format!(
                        "Successfully restored from backup {backup_id}"
                    )),
                    action: "Restore",
                },
            )
            .await;
            Ok(())
        }
        Err(e) => {
            let summary = e.log_summary();
            warn!(%name, backup_id, error = %summary, "restore API call failed");
            increment_backup_operations(app.spec.app.as_str(), "restore", "error");
            publish_event(
                recorder,
                obj_ref,
                TenantEvent {
                    type_: EventType::Warning,
                    reason: "RestoreFailed",
                    note: TenantSafeMessage::new(format!(
                        "Failed to restore from backup {backup_id}: {summary}"
                    )),
                    action: "Restore",
                },
            )
            .await;
            Err(TenantSafeMessage::new(format!(
                "restore API call failed: {summary}"
            )))
        }
    }
}

/// A discovered *arr app in the namespace with its service URL and API key.
#[derive(Debug)]
pub(crate) struct DiscoveredApp {
    name: String,
    /// The Kubernetes UID of the app. The Houndarr adoption path keys its
    /// registration mapping on this UID, so it stays stable across a rename (#924).
    uid: String,
    app_type: AppType,
    /// Hostname component (e.g. `"sonarr.default.svc"`).
    host: String,
    /// Port component, matching the `i32` type used by `ServicePort.port`.
    port: i32,
    api_key: String,
    instance: Option<String>,
}

impl DiscoveredApp {
    /// Compute the base URL from host and port components.
    /// Issue #14: Compute on demand instead of storing redundantly.
    fn base_url(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }
}

/// The Sonarr, Radarr, and Lidarr apps whose API key the operator could not read.
fn unreadable_arr_apps(unreadable: &[(AppType, String, String)]) -> Vec<String> {
    unreadable
        .iter()
        .filter(|(kind, ..)| matches!(kind, AppType::Sonarr | AppType::Radarr | AppType::Lidarr))
        .map(|(kind, name, cause)| {
            format!("{kind} {name}: cannot read the API key Secret: {cause}")
        })
        .collect()
}

/// Result of a namespace discovery pass.
#[derive(Debug)]
struct Discovery {
    apps: Vec<DiscoveredApp>,
    /// Apps that have an `apiKeySecret` which the operator could not read.
    unreadable: Vec<(AppType, String, String)>,
    /// Names of sync-eligible apps that carry no `apiKeySecret`.
    /// A keyless app cannot be synced, so a sync that auto-removes stale
    /// registrations must not treat it as a vanished app.
    keyless: Vec<(AppType, String)>,
}

async fn discover_apps(client: &Client, namespace: &str) -> Result<Discovery, TenantSafeMessage> {
    use kube::api::ListParams;

    let api = Api::<ServarrApp>::namespaced(client.clone(), namespace);
    let apps = api.list(&ListParams::default()).await.map_err(|e| {
        TenantSafeMessage::new(format!(
            "failed to list ServarrApps: {}",
            kube_err_public_summary(&e)
        ))
    })?;

    let mut discovered = Vec::new();
    let mut unreadable = Vec::new();
    let mut keyless = Vec::new();
    for app in &apps {
        // Discover Servarr apps and request coordinators that expose an
        // operator-managed API key. Plex is excluded: it uses plex.tv account
        // auth, so it has no api_key_secret and would always be skipped below.
        if !matches!(
            app.spec.app,
            AppType::Sonarr
                | AppType::Radarr
                | AppType::Lidarr
                | AppType::Seerr
                | AppType::Tautulli
        ) {
            continue;
        }

        let secret_name = match app.spec.api_key_secret.as_deref() {
            Some(s) => s,
            None => {
                keyless.push((app.spec.app.clone(), app.name_any()));
                continue;
            }
        };

        let api_key = match servarr_api::read_secret_key(client, namespace, secret_name, "api-key")
            .await
        {
            Ok(k) => k,
            Err(e) => {
                warn!(app = %app.name_any(), error = %e.log_summary(), "skipping app: failed to read API key");
                unreadable.push((app.spec.app.clone(), app.name_any(), e.public_summary()));
                continue;
            }
        };

        let app_name = servarr_resources::common::service_name(app);
        let defaults = servarr_crds::AppDefaults::try_for_app(&app.spec.app)
            .map_err(|e| TenantSafeMessage::new(format!("failed to load app defaults: {e}")))?;
        let svc_spec = app.spec.service.as_ref().unwrap_or(&defaults.service);
        let port = svc_spec.ports.first().map(|p| p.port).unwrap_or(80);
        let host = format!("{app_name}.{namespace}.svc");

        discovered.push(DiscoveredApp {
            name: app.name_any(),
            uid: app.uid().map(|u| u.to_string()).unwrap_or_default(),
            app_type: app.spec.app.clone(),
            host,
            port,
            api_key,
            instance: app.spec.instance.clone(),
        });
    }

    Ok(Discovery {
        apps: discovered,
        unreadable,
        keyless,
    })
}

/// Check if any Prowlarr instance with prowlarr_sync.enabled exists in the namespace.
async fn prowlarr_sync_exists(client: &Client, namespace: &str) -> bool {
    use kube::api::ListParams;
    let api = Api::<ServarrApp>::namespaced(client.clone(), namespace);
    match api.list(&ListParams::default()).await {
        Ok(list) => list.iter().any(|a| {
            a.spec.app == AppType::Prowlarr
                && a.spec.prowlarr_sync.as_ref().is_some_and(|s| s.enabled)
        }),
        Err(e) => {
            warn!(error = %kube_err_summary(&e), %namespace, "failed to list ServarrApps for prowlarr-sync check, assuming no sync exists");
            false
        }
    }
}

/// Sync Bazarr's Sonarr/Radarr integration via POST /api/system/settings.
///
/// Called on every reconcile when `bazarr_sync.enabled` is true.
async fn sync_bazarr_apps(
    client: &Client,
    bazarr: &ServarrApp,
    target_ns: &str,
    base_url_override: Option<&str>,
) -> Result<(), TenantSafeMessage> {
    let bazarr_name = bazarr.name_any();
    let ns = bazarr.namespace().unwrap_or_else(|| "default".into());

    // Read Bazarr's operator-managed API key
    let api_key_secret = servarr_resources::common::child_name(bazarr, "api-key");
    let bazarr_key = servarr_api::read_secret_key(client, &ns, &api_key_secret, "api-key")
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to read Bazarr API key: {}",
                e.public_summary()
            ))
        })?;

    let bazarr_app_name = servarr_resources::common::service_name(bazarr);
    let defaults = servarr_crds::AppDefaults::try_for_app(&bazarr.spec.app)
        .map_err(|e| TenantSafeMessage::new(format!("failed to load app defaults: {e}")))?;
    let svc_spec = bazarr.spec.service.as_ref().unwrap_or(&defaults.service);
    let port = svc_spec.ports.first().map(|p| p.port).unwrap_or(80);
    let bazarr_url = base_url_override
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{bazarr_app_name}.{ns}.svc:{port}"));

    let bazarr_client = servarr_api::BazarrClient::new(&bazarr_url, &bazarr_key).map_err(|e| {
        TenantSafeMessage::new(format!(
            "failed to create Bazarr client: {}",
            e.log_summary()
        ))
    })?;

    let auto_remove = bazarr
        .spec
        .bazarr_sync
        .as_ref()
        .map(|s| s.auto_remove)
        .unwrap_or(true);

    // Discover Sonarr and Radarr apps in the target namespace
    let Discovery {
        apps: discovered,
        unreadable,
        keyless,
    } = discover_apps(client, target_ns).await?;

    // An app with an unreadable or missing Secret still exists, so it keeps its
    // Bazarr integration.
    let exists = |kind: AppType| {
        discovered.iter().any(|a| a.app_type == kind)
            || unreadable.iter().any(|(t, ..)| *t == kind)
            || keyless.iter().any(|(t, ..)| *t == kind)
    };
    let has_sonarr = exists(AppType::Sonarr);
    let has_radarr = exists(AppType::Radarr);

    // An app that Bazarr needs and the operator cannot read is not a successful sync.
    let mut first_error: Option<TenantSafeMessage> = unreadable
        .iter()
        .find(|(t, ..)| matches!(t, AppType::Sonarr | AppType::Radarr))
        .map(|(_, name, _)| {
            TenantSafeMessage::new(format!("cannot read the API key Secret of {name}"))
        });

    for app in &discovered {
        match app.app_type {
            AppType::Sonarr => {
                info!(bazarr = %bazarr_name, sonarr = %app.name, "syncing Sonarr into Bazarr");
                if let Err(e) = bazarr_client
                    .configure_sonarr(&app.host, app.port, &app.api_key)
                    .await
                {
                    let summary = e.log_summary();
                    warn!(bazarr = %bazarr_name, sonarr = %app.name, error = %summary,
                        "failed to configure Sonarr in Bazarr");
                    first_error.get_or_insert_with(|| {
                        TenantSafeMessage::new(format!(
                            "configure_sonarr({}) failed: {summary}",
                            app.name
                        ))
                    });
                }
            }
            AppType::Radarr => {
                info!(bazarr = %bazarr_name, radarr = %app.name, "syncing Radarr into Bazarr");
                if let Err(e) = bazarr_client
                    .configure_radarr(&app.host, app.port, &app.api_key)
                    .await
                {
                    let summary = e.log_summary();
                    warn!(bazarr = %bazarr_name, radarr = %app.name, error = %summary,
                        "failed to configure Radarr in Bazarr");
                    first_error.get_or_insert_with(|| {
                        TenantSafeMessage::new(format!(
                            "configure_radarr({}) failed: {summary}",
                            app.name
                        ))
                    });
                }
            }
            _ => {}
        }
    }

    if auto_remove {
        if !has_sonarr && let Err(e) = bazarr_client.disable_sonarr().await {
            let summary = e.log_summary();
            warn!(bazarr = %bazarr_name, error = %summary, "failed to disable Sonarr in Bazarr");
            first_error.get_or_insert_with(|| {
                TenantSafeMessage::new(format!("disable_sonarr failed: {summary}"))
            });
        }
        if !has_radarr && let Err(e) = bazarr_client.disable_radarr().await {
            let summary = e.log_summary();
            warn!(bazarr = %bazarr_name, error = %summary, "failed to disable Radarr in Bazarr");
            first_error.get_or_insert_with(|| {
                TenantSafeMessage::new(format!("disable_radarr failed: {summary}"))
            });
        }
    }

    if let Some(e) = first_error {
        return Err(e);
    }

    Ok(())
}

/// Sync Sonarr, Radarr, Seerr, Tautulli, and Plex into Maintainerr.
///
/// Called on every reconcile when `maintainerr_sync.enabled` is true. Discovers
/// Sonarr, Radarr, Seerr, and Tautulli instances in the target namespace and
/// registers them with Maintainerr. split4k Sonarr/Radarr instances are discovered
/// as separate `ServarrApp`s, so each is registered independently. Plex is looked up
/// separately (it has no `api_key_secret` so `discover_namespace_apps` excludes it)
/// and synced using the plex.tv auth token from `plexTokenSecret`.
///
/// Registration is idempotent: existing Sonarr/Radarr servers are listed first and
/// already-registered names are skipped, so repeated reconciles do not accumulate
/// duplicate entries.
///
/// Per-app failures are logged and do not abort the loop, but the function returns
/// `Err` if any registration failed so the `MaintainerrSyncReady` status condition
/// reflects the partial failure. The caller converts this into a condition rather
/// than propagating it, so a sync failure never blocks the rest of reconciliation.
async fn sync_maintainerr_servers(
    client: &Client,
    maintainerr: &ServarrApp,
    target_ns: &str,
    base_url_override: Option<&str>,
) -> Result<(), TenantSafeMessage> {
    let maintainerr_name = maintainerr.name_any();
    let ns = maintainerr.namespace().unwrap_or_else(|| "default".into());

    // Read Maintainerr's operator-managed API key
    let api_key_secret = servarr_resources::common::child_name(maintainerr, "api-key");
    let maintainerr_key = servarr_api::read_secret_key(client, &ns, &api_key_secret, "api-key")
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to read Maintainerr API key: {}",
                e.public_summary()
            ))
        })?;

    let maintainerr_app_name = servarr_resources::common::service_name(maintainerr);
    let defaults = servarr_crds::AppDefaults::try_for_app(&maintainerr.spec.app)
        .map_err(|e| TenantSafeMessage::new(format!("failed to load app defaults: {e}")))?;
    let svc_spec = maintainerr
        .spec
        .service
        .as_ref()
        .unwrap_or(&defaults.service);
    // A Maintainerr service with no port is a malformed spec/defaults — surface it
    // rather than silently constructing a URL against the wrong port.
    let port = svc_spec.ports.first().map(|p| p.port).ok_or_else(|| {
        TenantSafeMessage::new(
            "Maintainerr service spec has no ports; check spec.service or app defaults",
        )
    })?;
    let maintainerr_url = base_url_override
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{maintainerr_app_name}.{ns}.svc:{port}"));

    let maintainerr_client =
        servarr_api::MaintainerrClient::new(&maintainerr_url, &maintainerr_key).map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to create Maintainerr client: {}",
                e.log_summary()
            ))
        })?;

    // One entry per failure, so the condition names each of them.
    let mut failed_apps: Vec<String> = Vec::new();

    // Read Plex token if configured
    let mut plex_token = None;
    if let Some(sync_spec) = &maintainerr.spec.maintainerr_sync
        && let Some(secret_name) = &sync_spec.plex_token_secret
    {
        match servarr_api::read_secret_key(client, &ns, secret_name, "plex-token").await {
            Ok(token) => plex_token = Some(token),
            // 404 = secret not found, intentional-skip case when Plex is optional
            Err(servarr_api::SecretError::Kube(ref e))
                if servarr_api::k8s::is_kube_not_found(e) =>
            {
                debug!(
                    maintainerr = %maintainerr_name,
                    secret = %secret_name,
                    namespace = %ns,
                    "Plex token secret not found; Plex will not be configured"
                );
            }
            // Any other Kube error (permission denied, timeout, connection failure, etc.)
            // is an infrastructure failure and should trigger backoff.
            Err(servarr_api::SecretError::Kube(e)) => {
                warn!(
                    maintainerr = %maintainerr_name,
                    secret = %secret_name,
                    namespace = %ns,
                    error = %kube_err_summary(&e),
                    "failed to read Plex token secret due to Kubernetes API error"
                );
                failed_apps.push("plex token: cannot read the Secret".to_string());
            }
            // Non-Kube errors (missing key in secret, invalid UTF-8) are a data/config
            // problem, not an infra failure — retrying won't fix a missing key.
            Err(e) => {
                warn!(
                    maintainerr = %maintainerr_name,
                    secret = %secret_name,
                    namespace = %ns,
                    error = %e,
                    "failed to read Plex token secret; Plex will not be configured"
                );
            }
        }
    }

    // Discover apps in the target namespace (excludes Plex since it uses plex.tv auth, not api_key_secret)
    let Discovery {
        apps: discovered,
        unreadable,
        keyless: _,
    } = discover_apps(client, target_ns).await?;
    failed_apps.extend(
        unreadable
            .iter()
            .filter(|(kind, ..)| !matches!(kind, AppType::Lidarr))
            .map(|(kind, name, cause)| {
                format!("{kind} {name}: cannot read the API key Secret: {cause}")
            }),
    );

    let mut sonarr_count = 0;
    let mut radarr_count = 0;
    let mut seerr_configured = false;
    let mut tautulli_configured = false;
    let mut plex_configured = false;

    // Lookup Plex separately (discover_namespace_apps filters it out due to missing api_key_secret)
    let plex_app = if plex_token.is_some() {
        let all_apps = Api::<ServarrApp>::namespaced(client.clone(), target_ns);
        match all_apps.list(&kube::api::ListParams::default()).await {
            Ok(list) => list
                .items
                .into_iter()
                .find(|app| app.spec.app == AppType::Plex),
            Err(e) => {
                warn!(maintainerr = %maintainerr_name, error = %kube_err_summary(&e),
                    "failed to list apps in target namespace; Plex will not be configured");
                failed_apps.push("plex: cannot list the apps of the target namespace".to_string());
                None
            }
        }
    } else {
        None
    };

    // List already-registered servers so re-registration is idempotent (#132).
    // On API error, propagate immediately to trigger controller retry with backoff (#199).
    // Do not fall back to empty set: that causes duplicate registrations on every transient
    // failure, with no reconcile error to trigger backoff.
    let existing_sonarr: std::collections::HashSet<String> = maintainerr_client
        .list_sonarr()
        .await
        .map_err(|e| {
            let summary = e.log_summary();
            error!(maintainerr = %maintainerr_name, error = %summary,
                "failed to list existing Sonarr servers from Maintainerr; aborting sync to prevent duplicates");
            TenantSafeMessage::new(format!("list_sonarr failed: {summary}"))
        })?
        .into_iter()
        .map(|s| s.name)
        .collect();
    let existing_radarr: std::collections::HashSet<String> = maintainerr_client
        .list_radarr()
        .await
        .map_err(|e| {
            let summary = e.log_summary();
            error!(maintainerr = %maintainerr_name, error = %summary,
                "failed to list existing Radarr servers from Maintainerr; aborting sync to prevent duplicates");
            TenantSafeMessage::new(format!("list_radarr failed: {summary}"))
        })?
        .into_iter()
        .map(|s| s.name)
        .collect();

    // Register all discovered apps. split4k instances appear as separate apps in discovery.
    for app in &discovered {
        match app.app_type {
            AppType::Sonarr => {
                if existing_sonarr.contains(&app.name) {
                    continue;
                }
                info!(maintainerr = %maintainerr_name, sonarr = %app.name, "syncing Sonarr into Maintainerr");
                if let Err(e) = maintainerr_client
                    .add_sonarr(&app.name, &app.base_url(), &app.api_key)
                    .await
                {
                    let error_summary = e.log_summary();
                    warn!(maintainerr = %maintainerr_name, sonarr = %app.name, error = %error_summary,
                        "failed to sync Sonarr to Maintainerr");
                    failed_apps.push(format!("sonarr {}: {error_summary}", app.name));
                } else {
                    sonarr_count += 1;
                }
            }
            AppType::Radarr => {
                if existing_radarr.contains(&app.name) {
                    continue;
                }
                info!(maintainerr = %maintainerr_name, radarr = %app.name, "syncing Radarr into Maintainerr");
                if let Err(e) = maintainerr_client
                    .add_radarr(&app.name, &app.base_url(), &app.api_key)
                    .await
                {
                    let error_summary = e.log_summary();
                    warn!(maintainerr = %maintainerr_name, radarr = %app.name, error = %error_summary,
                        "failed to sync Radarr to Maintainerr");
                    failed_apps.push(format!("radarr {}: {error_summary}", app.name));
                } else {
                    radarr_count += 1;
                }
            }
            AppType::Seerr if !seerr_configured => {
                info!(maintainerr = %maintainerr_name, seerr = %app.name, "syncing Seerr into Maintainerr");
                match maintainerr_client
                    .set_seerr(&app.base_url(), &app.api_key)
                    .await
                {
                    Ok(()) => seerr_configured = true,
                    Err(e) => {
                        let error_summary = e.log_summary();
                        warn!(maintainerr = %maintainerr_name, seerr = %app.name, error = %error_summary,
                            "failed to sync Seerr to Maintainerr");
                        failed_apps.push(format!("seerr {}: {error_summary}", app.name));
                    }
                }
            }
            AppType::Tautulli if !tautulli_configured => {
                info!(maintainerr = %maintainerr_name, tautulli = %app.name, "syncing Tautulli into Maintainerr");
                match maintainerr_client
                    .set_tautulli(&app.base_url(), &app.api_key)
                    .await
                {
                    Ok(()) => tautulli_configured = true,
                    Err(e) => {
                        let error_summary = e.log_summary();
                        warn!(maintainerr = %maintainerr_name, tautulli = %app.name, error = %error_summary,
                            "failed to sync Tautulli to Maintainerr");
                        failed_apps.push(format!("tautulli {}: {error_summary}", app.name));
                    }
                }
            }
            _ => {
                // Unhandled app type: duplicate Seerr/Tautulli, future variants, or unsupported types.
                // Log at debug level so the operator can see what was skipped (important for troubleshooting
                // missing Seerr/Tautulli instances beyond the first).
                debug!(maintainerr = %maintainerr_name, app = %app.name, app_type = ?app.app_type,
                    "skipping app type in Maintainerr sync");
            }
        }
    }

    // Sync Plex if discovered and token is available (Plex lookup done separately above).
    // No `plex_configured` guard needed: this is the only place Plex is configured.
    if let (Some(plex), Some(token)) = (&plex_app, &plex_token) {
        let plex_name = plex.name_any();
        let plex_ns = plex.namespace().unwrap_or_else(|| "default".into());
        let (plex_defaults, plex_defaults_failed) =
            match servarr_crds::AppDefaults::try_for_app(&plex.spec.app) {
                Ok(defaults) => (defaults.service, false),
                Err(e) => {
                    warn!(maintainerr = %maintainerr_name, plex = %plex_name, error = %e,
                        "failed to load app defaults for Plex");
                    failed_apps.push(format!("plex {plex_name}: cannot load the app defaults"));
                    (servarr_crds::ServiceSpec::default(), true)
                }
            };
        let plex_svc_spec = plex.spec.service.as_ref().unwrap_or(&plex_defaults);
        if let Some(plex_port) = plex_svc_spec.ports.first().map(|p| p.port as u16) {
            let plex_svc_name = servarr_resources::common::service_name(plex);
            let plex_host = format!("{plex_svc_name}.{plex_ns}.svc");

            info!(maintainerr = %maintainerr_name, plex = %plex_name, "syncing Plex into Maintainerr");
            // Token must be set before hostname/port: Maintainerr rejects Plex server
            // settings until an auth token is present (#156).
            if let Err(e) = maintainerr_client.set_plex_token(token).await {
                let error_summary = e.log_summary();
                warn!(maintainerr = %maintainerr_name, plex = %plex_name, error = %error_summary,
                    "failed to set Plex token in Maintainerr");
                failed_apps.push(format!("plex {plex_name} token: {error_summary}"));
            } else if let Err(e) = maintainerr_client.set_plex(&plex_host, plex_port).await {
                warn!(maintainerr = %maintainerr_name, plex = %plex_name, error = %e.log_summary(),
                    "failed to set Plex hostname/port in Maintainerr");
                failed_apps.push(format!("plex {plex_name} address: {}", e.log_summary()));
            } else {
                plex_configured = true;
            }
        } else {
            warn!(maintainerr = %maintainerr_name, plex = %plex_name,
                "Plex service spec has no ports; cannot sync to Maintainerr");
            // Don't double-count: a defaults-load failure already incremented `failures`
            // and is the root cause of these empty ports.
            if !plex_defaults_failed {
                failed_apps.push(format!("plex {plex_name}: the Service has no ports"));
            }
        }
    }

    let failures = u32::try_from(failed_apps.len()).unwrap_or(u32::MAX);
    info!(maintainerr = %maintainerr_name, sonarr_count, radarr_count,
        seerr_configured, tautulli_configured, plex_configured, failures,
        "Maintainerr sync complete");

    if failures > 0 {
        let message = cross_app::failure_message(failures, "Maintainerr", &failed_apps);
        return Err(TenantSafeMessage::new(message));
    }

    Ok(())
}

/// Patch Jellyfin env vars onto the Subgen Deployment.
///
/// Called on every reconcile when `subgen_sync.enabled` is true.
async fn sync_subgen_jellyfin(
    client: &Client,
    subgen: &ServarrApp,
    target_ns: &str,
    base_url_override: Option<&str>,
) -> Result<(), TenantSafeMessage> {
    let subgen_name = subgen.name_any();
    let ns = subgen.namespace().unwrap_or_else(|| "default".into());

    // Find Jellyfin in target namespace
    let all_apps = Api::<ServarrApp>::namespaced(client.clone(), target_ns);
    let app_list = all_apps
        .list(&kube::api::ListParams::default())
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to list ServarrApps: {}",
                kube_err_public_summary(&e)
            ))
        })?;

    let jellyfin = match app_list
        .items
        .iter()
        .find(|a| a.spec.app == AppType::Jellyfin)
    {
        Some(j) => j,
        None => {
            warn!(subgen = %subgen_name,
                "subgen-sync: no Jellyfin CR found in namespace {target_ns}, skipping");
            return Err(TenantSafeMessage::new(format!(
                "no Jellyfin CR found in namespace {target_ns}"
            )));
        }
    };

    // Verify Jellyfin's API key secret is accessible (fail fast before patching Deployment).
    let jf_secret_name = match jellyfin.spec.api_key_secret.as_deref() {
        Some(s) => s.to_string(),
        None => {
            warn!(subgen = %subgen_name,
                "subgen-sync: Jellyfin CR has no apiKeySecret, skipping");
            return Err(TenantSafeMessage::new(
                "Jellyfin CR has no apiKeySecret configured",
            ));
        }
    };
    // Verify the secret is readable; the Deployment will reference it via secretKeyRef.
    servarr_api::read_secret_key(client, target_ns, &jf_secret_name, "api-key")
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "Jellyfin API key secret {jf_secret_name} unreadable: {}",
                e.public_summary()
            ))
        })?;

    let jf_app_name = servarr_resources::common::service_name(jellyfin);
    let jf_defaults = servarr_crds::AppDefaults::try_for_app(&jellyfin.spec.app)
        .map_err(|e| TenantSafeMessage::new(format!("failed to load app defaults: {e}")))?;
    let jf_svc_spec = jellyfin
        .spec
        .service
        .as_ref()
        .unwrap_or(&jf_defaults.service);
    let jf_port = jf_svc_spec.ports.first().map(|p| p.port).unwrap_or(8096);
    let jf_url = base_url_override
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{jf_app_name}.{target_ns}.svc:{jf_port}"));

    // Patch the env vars onto the Subgen Deployment via SSA.
    // JELLYFIN_TOKEN uses secretKeyRef so the token is never stored plaintext in the Deployment.
    let deploy_api = Api::<Deployment>::namespaced(client.clone(), &ns);
    let pp = PatchParams::apply(FIELD_MANAGER).force();
    let patch = serde_json::json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": { "name": &subgen_name },
        "spec": {
            "template": {
                "spec": {
                    "containers": [{
                        "name": subgen.spec.app.as_str(),
                        "env": [
                            { "name": "JELLYFIN_SERVER", "value": jf_url },
                            {
                                "name": "JELLYFIN_TOKEN",
                                "valueFrom": {
                                    "secretKeyRef": {
                                        "name": &jf_secret_name,
                                        "key": "api-key"
                                    }
                                }
                            },
                        ]
                    }]
                }
            }
        }
    });

    deploy_api
        .patch(&subgen_name, &pp, &Patch::Apply(patch))
        .await
        .map_err(|e| {
            TenantSafeMessage::new(format!(
                "failed to patch Subgen Deployment: {}",
                kube_err_public_summary(&e)
            ))
        })?;

    info!(subgen = %subgen_name, jellyfin = %jf_app_name, "subgen-sync: injected Jellyfin env vars");
    Ok(())
}

/// Check if any Seerr instance with seerr_sync.enabled exists in the namespace.
async fn seerr_sync_exists(client: &Client, namespace: &str) -> bool {
    use kube::api::ListParams;
    let api = Api::<ServarrApp>::namespaced(client.clone(), namespace);
    match api.list(&ListParams::default()).await {
        Ok(list) => list.iter().any(|a| {
            a.spec.app == AppType::Seerr && a.spec.seerr_sync.as_ref().is_some_and(|s| s.enabled)
        }),
        Err(e) => {
            warn!(error = %kube_err_summary(&e), %namespace, "failed to list ServarrApps for seerr-sync check, assuming no sync exists");
            false
        }
    }
}

fn chrono_now() -> String {
    // ISO 8601 timestamp with seconds precision
    use chrono::{SecondsFormat, Utc};
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Return true if `v` is a Kubernetes zero/default value that the API server
/// omits when serialising resources (false, 0, "", null).  A field absent from
/// `actual` but present as a zero value in `desired` is not real drift.
fn is_zero_value(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Bool(false) | serde_json::Value::Null => true,
        serde_json::Value::Number(n) => n.as_i64() == Some(0) || n.as_f64() == Some(0.0),
        serde_json::Value::String(s) => s.is_empty(),
        _ => false,
    }
}

/// Return paths where `desired` differs from `actual` for debugging drift.
fn json_diff_paths(
    desired: &serde_json::Value,
    actual: &serde_json::Value,
    path: String,
) -> Vec<String> {
    use serde_json::Value;
    match (desired, actual) {
        (Value::Object(d), Value::Object(a)) => d
            .iter()
            .flat_map(|(k, dv)| {
                let p = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                match a.get(k) {
                    Some(av) => json_diff_paths(dv, av, p),
                    // Kubernetes omits zero-value fields; treat as non-diff.
                    None if is_zero_value(dv) => vec![],
                    None => vec![format!("{p}: missing in actual")],
                }
            })
            .collect(),
        (Value::Array(d), Value::Array(a)) if d.len() == a.len() => d
            .iter()
            .zip(a.iter())
            .enumerate()
            .flat_map(|(i, (dv, av))| json_diff_paths(dv, av, format!("{path}[{i}]")))
            .collect(),
        (Value::Array(d), Value::Array(a)) => {
            vec![format!("{path}: array length {0} vs {1}", d.len(), a.len())]
        }
        _ if desired == actual => vec![],
        _ => vec![format!("{path}: {desired} vs {actual}")],
    }
}

/// Check that every field in `desired` exists with the same value in `actual`.
/// Extra fields in `actual` (e.g. Kubernetes defaults) are ignored.
/// Fields absent from `actual` but present as zero values in `desired` are
/// not considered drift — Kubernetes omits zero-value fields on read.
fn json_is_subset(desired: &serde_json::Value, actual: &serde_json::Value) -> bool {
    use serde_json::Value;
    match (desired, actual) {
        (Value::Object(d), Value::Object(a)) => d.iter().all(|(k, dv)| match a.get(k) {
            Some(av) => json_is_subset(dv, av),
            None => is_zero_value(dv),
        }),
        (Value::Array(d), Value::Array(a)) => {
            d.len() == a.len()
                && d.iter()
                    .zip(a.iter())
                    .all(|(dv, av)| json_is_subset(dv, av))
        }
        // Leaf values: exact match
        _ => desired == actual,
    }
}

#[cfg(test)]
mod api_key_secret_tests;

#[cfg(test)]
mod tests {
    use super::cleanup::{
        SonarrSeerr, cleanup_prowlarr_registration_body, cleanup_seerr_registration_body,
        seerr_remove_server,
    };
    use super::cleanup_classify::{ClassifyCleanupSeverity, CleanupSeverity, RetryOutlook};
    use super::download_health::remediate::{
        poll_until_settled, poll_with_budget, remediate_stale_torrents,
    };
    use super::download_health::report::{build_download_health_condition, report_stale_torrents};
    use super::download_health::{
        RemediationOutcome, is_confirmed_missing, is_missing_data_torrent,
        partition_unavailable_dirs,
    };
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{body_json, body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    // ---- Error::Display (log-safe by construction — see kube_err_summary) ----

    #[test]
    fn error_display_kube_variant_drops_message_keeps_status_code() {
        let status = kube::core::Status {
            code: 403,
            message: "secrets \"super-secret-name\" is forbidden: User cannot get".to_string(),
            reason: "Forbidden".to_string(),
            ..Default::default()
        };
        let err = Error::Kube(kube::Error::Api(Box::new(status)));
        let summary = err.to_string();
        assert!(
            summary.contains("403"),
            "summary should keep the status code: {summary}"
        );
        assert!(
            !summary.contains("super-secret-name"),
            "summary must not leak the raw API server message: {summary}"
        );
    }

    #[test]
    fn error_public_summary_kube_variant_collapses_non_api_with_no_passthrough() {
        let err = Error::Kube(kube::Error::LinesCodecMaxLineLengthExceeded);
        let summary = err.public_summary();
        assert_ne!(summary, err.to_string());
    }

    #[test]
    fn error_public_summary_non_kube_variant_passes_through_unchanged() {
        let err = Error::AppDefaults("missing entry for AppType::Radarr".to_string());
        assert_eq!(err.public_summary(), err.to_string());
    }

    // ---- publish_deprecated_image_override (#549 extraction) ----
    //
    // Unit-testable independently of the full reconcile wiremock harness: only the Events-API
    // POST this function itself makes is mocked.

    #[tokio::test]
    async fn publish_deprecated_image_override_posts_expected_event() {
        let mock_server = MockServer::start().await;
        let client = crate::testutils::build_mock_client(&mock_server.uri()).await;
        let recorder = Recorder::new(
            client,
            kube::runtime::events::Reporter {
                controller: "test-controller".into(),
                instance: None,
            },
        );
        let obj_ref = k8s_openapi::api::core::v1::ObjectReference {
            kind: Some("ServarrApp".into()),
            name: Some("my-seerr".into()),
            namespace: Some("test".into()),
            uid: Some("app-uid-1".into()),
            ..Default::default()
        };

        Mock::given(method("POST"))
            .and(path("/apis/events.k8s.io/v1/namespaces/test/events"))
            .and(body_partial_json(json!({
                "reason": "DeprecatedImageOverride",
                "type": "Warning"
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "apiVersion": "events.k8s.io/v1",
                "kind": "Event",
                "metadata": {
                    "name": "test-event",
                    "namespace": "test",
                    "uid": "event-uid-1",
                    "resourceVersion": "300"
                }
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        publish_deprecated_image_override(&recorder, &obj_ref, "seerr").await;

        // The POST mock's expect(1) is verified when mock_server drops.
    }

    // ---- result_to_condition golden tests ----

    #[test]
    fn result_to_condition_api_error_message_is_byte_identical_to_pre_sanitization() {
        // Golden test (#443): an ApiResponse whose body would leak through the raw Display
        // must still produce exactly the pre-existing sanitized Condition message.
        let err = servarr_api::ApiError::ApiResponse {
            status: 401,
            body: "super-secret-leaky-body".to_string(),
        };
        let result: Result<(), TenantSafeMessage> = Err(TenantSafeMessage::from(err));
        let spec = ConditionSpec {
            condition_type: "Restore",
            ok_reason: "Succeeded",
            ok_message: TenantSafeMessage::new("restore succeeded"),
            fail_reason: "Failed",
            fail_log: "restore failed",
        };
        let condition = result_to_condition(result, spec, "my-app", "2026-07-31T00:00:00Z");
        assert_eq!(condition.message, "HTTP API error (status: 401)");
    }

    // ---- is_missing_data_torrent / build_download_health_condition (#483) ----

    fn torrent(id: i64, error: i64, error_string: &str) -> servarr_api::TorrentInfo {
        servarr_api::TorrentInfo {
            id,
            name: format!("torrent-{id}"),
            error: Some(error),
            error_string: error_string.to_string(),
            status: Some(0),
            hash_string: format!("hash-{id}"),
            percent_done: Some(0.0),
            download_dir: "/downloads".to_string(),
        }
    }

    #[test]
    fn is_missing_data_torrent_matches_local_error_with_zero_percent_done() {
        let t = torrent(1, 3, "No Data Found! Ensure your drives are connected.");
        assert!(is_missing_data_torrent(&t));
    }

    #[test]
    fn is_missing_data_torrent_requires_nonzero_error() {
        // errorString can be stale/leftover even after the error clears; error == 0 is
        // the authoritative "no current problem" signal.
        let t = torrent(1, 0, "no data found!");
        assert!(!is_missing_data_torrent(&t));
    }

    #[test]
    fn is_missing_data_torrent_ignores_unrelated_errors() {
        let t = torrent(1, 1, "tracker gave a warning");
        assert!(!is_missing_data_torrent(&t));
    }

    #[test]
    fn is_missing_data_torrent_ignores_tracker_error_even_with_matching_text() {
        // error == 2 (TR_STAT_TRACKER_ERROR) carries an errorString supplied by the
        // torrent's tracker, not the local filesystem. A hostile tracker returning
        // "no data found" in its failure reason must not trigger removal (#483).
        let t = torrent(1, 2, "no data found! (tracker failure reason)");
        assert!(!is_missing_data_torrent(&t));
    }

    #[test]
    fn is_missing_data_torrent_matches_completed_torrent_whose_data_is_gone() {
        // A finished torrent keeps `percentDone == 1.0` until Transmission re-verifies it. The
        // detection predicate must still match it, or it is dropped before verify runs (#840).
        let mut t = torrent(1, 3, "No data found!");
        t.percent_done = Some(1.0);
        assert!(is_missing_data_torrent(&t));
    }

    #[test]
    fn is_confirmed_missing_requires_zero_percent_done() {
        // TR_STAT_LOCAL_ERROR (3) also covers permissions/disk-full/read-only-remount. Only a
        // torrent at 0% after verify is removed. One that still holds data stays (#537, #840).
        let mut t = torrent(1, 3, "Permission denied");
        t.percent_done = Some(0.97);
        assert!(!is_confirmed_missing(&t));
        t.percent_done = Some(0.0);
        assert!(is_confirmed_missing(&t));
    }

    #[test]
    fn partition_holds_back_when_idle_stopped_sibling_is_present() {
        // A stopped torrent with no error does not check its data, so it cannot show the mount
        // is present. The erroring torrents in the same directory stay held back (#847).
        let idle = servarr_api::TorrentInfo {
            status: Some(0),
            ..torrent_in_dir(torrent(3, 0, ""), "/mnt/a")
        };
        let torrents = vec![
            torrent_in_dir(torrent(1, 3, "no data found"), "/mnt/a"),
            torrent_in_dir(torrent(2, 3, "no data found"), "/mnt/a"),
            idle,
        ];
        assert_eq!(partitioned_ids(torrents), (vec![], 2));
    }

    proptest::proptest! {
        /// An idle stopped torrent (no error) says nothing about the mount, so adding any number
        /// of them to any directory must not change which torrents are held back (#847).
        #[test]
        fn idle_stopped_torrents_never_change_the_partition(
            specs in proptest::collection::vec(
                (prop_oneof![Just(0_i64), Just(3)], prop_oneof![Just(0_i64), Just(4), Just(6)], 0_usize..3),
                0..12,
            ),
            idle_dirs in proptest::collection::vec(0_usize..3, 0..6),
        ) {
            const DIRS: [&str; 3] = ["/mnt/a", "/mnt/b", "/mnt/c"];
            let base: Vec<_> = specs
                .iter()
                .enumerate()
                .map(|(i, (error, status, dir))| servarr_api::TorrentInfo {
                    status: Some(*status),
                    ..torrent_in_dir(torrent(i64::try_from(i).unwrap_or(0), *error, ""), DIRS[*dir])
                })
                .collect();
            let idle: Vec<_> = idle_dirs
                .iter()
                .enumerate()
                .map(|(i, dir)| servarr_api::TorrentInfo {
                    status: Some(0),
                    ..torrent_in_dir(torrent(1000 + i64::try_from(i).unwrap_or(0), 0, ""), DIRS[*dir])
                })
                .collect();
            let mut with_idle = base.clone();
            with_idle.extend(idle);
            proptest::prop_assert_eq!(partitioned_ids(base), partitioned_ids(with_idle));
        }
    }

    #[test]
    fn partition_does_not_treat_a_sibling_without_status_or_error_as_idle() {
        // Omitted fields are unknown, not "stopped with no error". Such a sibling stays counted
        // as a possibly healthy torrent, so the erroring torrents are not held back (#847).
        let unknown = servarr_api::TorrentInfo {
            status: None,
            error: None,
            ..torrent_in_dir(torrent(3, 0, ""), "/mnt/a")
        };
        let torrents = vec![
            torrent_in_dir(torrent(1, 3, "no data found"), "/mnt/a"),
            torrent_in_dir(torrent(2, 3, "no data found"), "/mnt/a"),
            unknown,
        ];
        assert_eq!(partitioned_ids(torrents), (vec![1, 2], 0));
    }

    #[test]
    fn partition_keeps_stale_when_active_healthy_sibling_is_present() {
        // An actively seeding torrent with no error proves the directory is mounted, so the
        // erroring torrents are not held back (#840).
        let seeding = servarr_api::TorrentInfo {
            status: Some(6),
            ..torrent_in_dir(torrent(3, 0, ""), "/mnt/a")
        };
        let torrents = vec![
            torrent_in_dir(torrent(1, 3, "no data found"), "/mnt/a"),
            torrent_in_dir(torrent(2, 3, "no data found"), "/mnt/a"),
            seeding,
        ];
        assert_eq!(partitioned_ids(torrents), (vec![1, 2], 0));
    }

    fn torrent_in_dir(mut t: servarr_api::TorrentInfo, dir: &str) -> servarr_api::TorrentInfo {
        t.download_dir = dir.to_string();
        t
    }

    fn partitioned_ids(torrents: Vec<servarr_api::TorrentInfo>) -> (Vec<i64>, usize) {
        let (stale, held) = partition_unavailable_dirs(torrents);
        (stale.iter().map(|t| t.id).collect(), held)
    }

    fn in_dir(id: i64, error: i64, dir: &str) -> servarr_api::TorrentInfo {
        let mut t = torrent(id, error, "");
        t.download_dir = dir.to_string();
        t
    }

    #[test]
    fn torrent_health_fields_request_download_dir() {
        // partition_unavailable_dirs reads download_dir. Without this field in the request
        // every torrent reports "" and the unmounted-directory guard never runs (#840).
        assert!(super::download_health::TORRENT_HEALTH_FIELDS.contains(&"downloadDir"));
    }

    #[test]
    fn partition_groups_trailing_slash_with_plain_directory() {
        let torrents = vec![in_dir(1, 3, "/mnt/a/"), in_dir(2, 3, "/mnt/a")];
        assert_eq!(partitioned_ids(torrents), (vec![], 2));
    }

    #[test]
    fn split_missing_hash_drops_torrents_without_hash() {
        let mut hashless = torrent(1, 3, "");
        hashless.hash_string.clear();
        let kept = torrent(2, 3, "");
        let (with_hash, missing) = super::download_health::split_missing_hash(vec![hashless, kept]);
        assert_eq!(with_hash.iter().map(|t| t.id).collect::<Vec<_>>(), vec![2]);
        assert_eq!(missing, 1);
    }

    proptest! {
        #[test]
        fn partition_never_loses_a_local_error_torrent(
            rows in proptest::collection::vec(
                (0usize..4, proptest::sample::select(vec![0i64, 3])),
                0..30,
            ),
        ) {
            let dirs = ["", "/a", "/a/", "/b"];
            let torrents: Vec<_> = rows
                .iter()
                .enumerate()
                .map(|(i, (d, e))| in_dir(i as i64, *e, dirs[*d]))
                .collect();
            let erroring = torrents.iter().filter(|t| t.error == Some(3)).count();
            let (stale, held) = partition_unavailable_dirs(torrents);
            prop_assert_eq!(stale.len() + held, erroring);
        }
    }

    #[test]
    fn partition_holds_back_torrents_when_whole_directory_errors() {
        // Two torrents in one directory, both erroring: the mount is the likely cause (#840).
        let torrents = vec![in_dir(1, 3, "/mnt/a"), in_dir(2, 3, "/mnt/a")];
        assert_eq!(partitioned_ids(torrents), (vec![], 2));
    }

    #[test]
    fn partition_keeps_single_torrent_directory_removable() {
        // One torrent cannot show a directory-wide failure. It stays a removal candidate.
        let torrents = vec![in_dir(1, 3, "/mnt/a")];
        assert_eq!(partitioned_ids(torrents), (vec![1], 0));
    }

    #[test]
    fn partition_keeps_directory_removable_when_a_sibling_is_healthy() {
        let torrents = vec![in_dir(1, 3, "/mnt/a"), in_dir(2, 0, "/mnt/a")];
        assert_eq!(partitioned_ids(torrents), (vec![1], 0));
    }

    #[test]
    fn partition_ignores_torrents_without_download_dir() {
        // An omitted downloadDir reads as "". Unrelated torrents must not group under it.
        let torrents = vec![in_dir(1, 3, ""), in_dir(2, 3, "")];
        assert_eq!(partitioned_ids(torrents), (vec![1, 2], 0));
    }

    #[test]
    fn build_download_health_condition_held_back_reports_unavailable_directory() {
        let outcome = RemediationOutcome {
            ..Default::default()
        };
        let cond = build_download_health_condition(3, 3, &outcome, "2026-08-05T00:00:00Z");
        assert_eq!(cond.status, "False");
        assert_eq!(cond.reason, "DownloadDirUnavailable");
    }

    #[test]
    fn build_download_health_condition_all_recovered_is_ok() {
        let outcome = RemediationOutcome {
            removed: Vec::new(),
            confirmed_orphaned: Vec::new(),
            still_pending: Vec::new(),
            ..Default::default()
        };
        let cond = build_download_health_condition(2, 0, &outcome, "2026-08-05T00:00:00Z");
        assert_eq!(cond.status, "True");
        assert_eq!(cond.reason, "DataRecovered");
    }

    #[test]
    fn build_download_health_condition_removed_is_fail() {
        let outcome = RemediationOutcome {
            removed: vec!["hash1".to_string()],
            confirmed_orphaned: Vec::new(),
            still_pending: Vec::new(),
            ..Default::default()
        };
        let cond = build_download_health_condition(1, 0, &outcome, "2026-08-05T00:00:00Z");
        assert_eq!(cond.status, "False");
        assert_eq!(cond.reason, "MissingDataDetected");
        assert!(cond.message.contains("1 removed"));
    }

    #[test]
    fn build_download_health_condition_pending_is_fail() {
        let outcome = RemediationOutcome {
            removed: Vec::new(),
            confirmed_orphaned: Vec::new(),
            still_pending: vec!["hash1".to_string(), "hash2".to_string()],
            ..Default::default()
        };
        let cond = build_download_health_condition(2, 0, &outcome, "2026-08-05T00:00:00Z");
        assert_eq!(cond.status, "False");
        assert!(cond.message.contains("2 pending verify"));
    }

    #[test]
    fn build_download_health_condition_confirmed_orphaned_is_fail_and_not_recovered() {
        // Verified as still erroring but not removed because auto_remove is disabled (#498) --
        // must not be counted as "recovered".
        let outcome = RemediationOutcome {
            removed: Vec::new(),
            confirmed_orphaned: vec!["hash1".to_string()],
            still_pending: Vec::new(),
            ..Default::default()
        };
        let cond = build_download_health_condition(1, 0, &outcome, "2026-08-05T00:00:00Z");
        assert_eq!(cond.status, "False");
        assert!(cond.message.contains("1 confirmed orphaned"));
        assert!(cond.message.contains("0 removed"));
    }

    // ---- poll_until_settled (#483) ----

    #[tokio::test]
    async fn poll_until_settled_returns_immediately_when_not_checking() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {
                    "torrents": [{"id": 1, "name": "x", "error": 3, "errorString": "no data found", "status": 0, "hashString": "hash-1", "percentDone": 0.0}]
                }
            })))
            .mount(&mock_server)
            .await;

        let client = servarr_api::TransmissionClient::new(&mock_server.uri(), None).unwrap();
        let settled = poll_until_settled(&client, &["hash-1"]).await.unwrap();
        assert_eq!(settled.len(), 1);
        assert_eq!(settled[0].status, Some(0));
    }

    // An RPC error during the poll must surface as Err, not as an empty "still pending" list (#845).
    #[tokio::test(start_paused = true)]
    async fn poll_until_settled_reports_rpc_error_as_err() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock_server)
            .await;

        let client = servarr_api::TransmissionClient::new(&mock_server.uri(), None).unwrap();
        let result = poll_until_settled(&client, &["hash-1"]).await;
        assert_eq!(result.err(), Some("torrent-get"));
    }

    // start_paused: VERIFY_POLL_ATTEMPTS x VERIFY_POLL_INTERVAL is ~50s of real sleeps
    // (#537, widened for large batches) -- paused virtual time auto-advances through the
    // idle sleeps between mock-server round trips instead of burning wall-clock time.
    #[tokio::test]
    async fn poll_until_settled_gives_up_and_returns_empty_when_still_checking() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {
                    "torrents": [{"id": 1, "name": "x", "error": 3, "errorString": "no data found", "status": 2, "hashString": "hash-1"}]
                }
            })))
            .mount(&mock_server)
            .await;

        let client = servarr_api::TransmissionClient::new(&mock_server.uri(), None).unwrap();
        let settled = poll_with_budget(&client, &["hash-1"], 3, Duration::ZERO)
            .await
            .unwrap();
        assert!(
            settled.is_empty(),
            "still-checking torrents must not be treated as settled"
        );
    }

    // ---- remediate_stale_torrents (#483) ----

    #[tokio::test]
    async fn remediate_stale_torrents_removes_torrent_still_erroring_after_verify() {
        let mock_server = MockServer::start().await;

        // torrent-verify: always succeeds
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-verify"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success", "arguments": {}
            })))
            .mount(&mock_server)
            .await;
        // torrent-get: already settled (status 0), still erroring — used for both the
        // initial detect call and the post-verify poll.
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(serde_json::json!({"method": "torrent-get"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {
                    "torrents": [{"id": 1, "name": "x", "error": 3, "errorString": "no data found", "status": 0, "hashString": "hash-1", "percentDone": 0.0}]
                }
            })))
            .mount(&mock_server)
            .await;
        // torrent-remove: expect exactly one call, addressed by hash (not the numeric id) and
        // with delete-local-data=false
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-remove", "arguments": {"ids": ["hash-1"], "delete-local-data": false}}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success", "arguments": {}
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        let client = servarr_api::TransmissionClient::new(&mock_server.uri(), None).unwrap();
        let stale = vec![torrent(1, 3, "no data found")];
        let outcome = remediate_stale_torrents(&client, &stale, true).await;

        assert_eq!(outcome.removed, vec!["hash-1".to_string()]);
        assert!(outcome.confirmed_orphaned.is_empty());
        assert!(outcome.still_pending.is_empty());
    }

    #[tokio::test]
    async fn remediate_stale_torrents_keeps_torrent_that_still_has_data_after_verify() {
        // Post-verify the torrent errors but holds 97% of its data. Only a 0% torrent is
        // removed, so this one must stay pending and no torrent-remove may be sent (#840).
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-verify"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success", "arguments": {}
            })))
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(serde_json::json!({"method": "torrent-get"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {
                    "torrents": [{"id": 1, "name": "x", "error": 3, "errorString": "Permission denied", "status": 0, "hashString": "hash-1", "percentDone": 0.97}]
                }
            })))
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-remove"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success", "arguments": {}
            })))
            .expect(0)
            .mount(&mock_server)
            .await;

        let client = servarr_api::TransmissionClient::new(&mock_server.uri(), None).unwrap();
        let mut stale_torrent = torrent(1, 3, "Permission denied");
        stale_torrent.percent_done = Some(0.97);
        let outcome = remediate_stale_torrents(&client, &[stale_torrent], true).await;

        assert!(outcome.removed.is_empty());
        assert!(outcome.still_pending.is_empty());
        assert_eq!(outcome.settled_with_data, vec!["hash-1".to_string()]);
    }

    /// A torrent that settles with error 3 and no `percentDone` has an unknown data state. It
    /// must not be reported as data present, and it must not be removed (#856).
    #[tokio::test]
    async fn remediate_reports_missing_percent_done_as_unknown_not_data_present() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-verify"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success", "arguments": {}
            })))
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(serde_json::json!({"method": "torrent-get"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {
                    "torrents": [{"id": 1, "name": "x", "error": 3, "errorString": "no data found", "status": 0, "hashString": "hash-1"}]
                }
            })))
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-remove"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success", "arguments": {}
            })))
            .expect(0)
            .mount(&mock_server)
            .await;

        let client = servarr_api::TransmissionClient::new(&mock_server.uri(), None).unwrap();
        let mut stale_torrent = torrent(1, 3, "no data found");
        stale_torrent.percent_done = None;
        let outcome = remediate_stale_torrents(&client, &[stale_torrent], true).await;

        assert!(outcome.removed.is_empty());
        assert!(outcome.settled_with_data.is_empty());
        assert_eq!(outcome.settled_unknown, vec!["hash-1".to_string()]);
    }

    #[tokio::test]
    async fn remediate_stale_torrents_does_not_remove_when_auto_remove_disabled() {
        let mock_server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-verify"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success", "arguments": {}
            })))
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(serde_json::json!({"method": "torrent-get"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {
                    "torrents": [{"id": 1, "name": "x", "error": 3, "errorString": "no data found", "status": 0, "hashString": "hash-1", "percentDone": 0.0}]
                }
            })))
            .mount(&mock_server)
            .await;
        // torrent-remove must never be called when auto_remove is disabled, even for a
        // torrent confirmed still erroring after verify (#498).
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-remove"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success", "arguments": {}
            })))
            .expect(0)
            .mount(&mock_server)
            .await;

        let client = servarr_api::TransmissionClient::new(&mock_server.uri(), None).unwrap();
        let stale = vec![torrent(1, 3, "no data found")];
        let outcome = remediate_stale_torrents(&client, &stale, false).await;

        assert!(outcome.removed.is_empty());
        assert_eq!(outcome.confirmed_orphaned, vec!["hash-1".to_string()]);
        assert!(outcome.still_pending.is_empty());
    }

    #[tokio::test]
    async fn remediate_stale_torrents_does_not_remove_while_still_checking() {
        let mock_server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-verify"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success", "arguments": {}
            })))
            .mount(&mock_server)
            .await;
        // Always reports "still verifying" (status 2) — poll never settles.
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(serde_json::json!({"method": "torrent-get"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {
                    "torrents": [{"id": 1, "name": "x", "error": 3, "errorString": "no data found", "status": 2, "hashString": "hash-1"}]
                }
            })))
            .mount(&mock_server)
            .await;
        // torrent-remove must never be called while still checking.
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-remove"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success", "arguments": {}
            })))
            .expect(0)
            .mount(&mock_server)
            .await;

        let client = servarr_api::TransmissionClient::new(&mock_server.uri(), None).unwrap();
        let stale = vec![torrent(1, 3, "no data found")];
        let outcome = remediate_stale_torrents(&client, &stale, true).await;

        assert!(outcome.removed.is_empty());
        assert!(outcome.confirmed_orphaned.is_empty());
        assert_eq!(outcome.still_pending, vec!["hash-1".to_string()]);
    }

    #[tokio::test]
    async fn remediate_stale_torrents_skips_verify_for_torrent_already_checking() {
        let mock_server = MockServer::start().await;

        // torrent-verify must never be called for a torrent that's already checking —
        // restarting the hash on every reconcile would mean it never converges.
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-verify"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success", "arguments": {}
            })))
            .expect(0)
            .mount(&mock_server)
            .await;

        let client = servarr_api::TransmissionClient::new(&mock_server.uri(), None).unwrap();
        let mut t = torrent(1, 3, "no data found");
        t.status = Some(2); // already verifying
        let outcome = remediate_stale_torrents(&client, &[t], true).await;

        assert!(outcome.removed.is_empty());
        assert!(outcome.confirmed_orphaned.is_empty());
        assert_eq!(outcome.still_pending, vec!["hash-1".to_string()]);
    }

    // ---- report_stale_torrents (#483) ----

    #[tokio::test]
    async fn report_stale_torrents_publishes_download_data_missing_event() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;

        let app = make_test_app("my-transmission", "test", AppType::Transmission);
        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());

        let stale = vec![torrent(1, 3, "sensitive-torrent-name")];
        let outcome = RemediationOutcome {
            removed: vec!["hash-1".to_string()],
            confirmed_orphaned: Vec::new(),
            still_pending: Vec::new(),
            ..Default::default()
        };
        report_stale_torrents(&recorder, &obj_ref, &stale, &outcome, 0).await;

        let bodies = event_post_bodies(&mock_server).await;
        assert_eq!(bodies.len(), 1, "expected exactly one Event POST");
        assert_eq!(bodies[0]["reason"], "DownloadDataMissing");
        assert_eq!(bodies[0]["type"], "Warning");
        let note = bodies[0]["note"].as_str().unwrap();
        assert!(note.contains("1 removed as orphaned"));
        assert!(
            note.contains('1'),
            "note should carry the torrent id: {note}"
        );
        assert!(
            !note.contains("sensitive-torrent-name"),
            "torrent names (tracker-controlled content) must not reach the tenant-visible \
             Event note: {note}"
        );
    }

    #[tokio::test]
    async fn report_stale_torrents_publishes_nothing_when_fully_recovered() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;

        let app = make_test_app("my-transmission", "test", AppType::Transmission);
        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());

        let stale = vec![torrent(1, 3, "no data found")];
        let outcome = RemediationOutcome {
            removed: Vec::new(),
            confirmed_orphaned: Vec::new(),
            still_pending: Vec::new(),
            ..Default::default()
        };
        report_stale_torrents(&recorder, &obj_ref, &stale, &outcome, 0).await;

        let bodies = event_post_bodies(&mock_server).await;
        assert!(
            bodies.is_empty(),
            "a fully-recovered outcome should not publish a Warning Event"
        );
    }

    // ---- check_download_client_health credential fail-closed (#483) ----

    #[tokio::test]
    async fn check_download_client_health_fails_closed_on_partial_credentials() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;

        // Secret has "username" but not "password" — a partial read.
        mount_secret_mock(
            &mock_server,
            "test",
            "tx-admin-creds",
            json!({"username": "YWRtaW4="}),
        )
        .await;

        let mut app = make_test_app("my-transmission", "test", AppType::Transmission);
        app.spec.api_health_check = Some(servarr_crds::ApiHealthCheckSpec {
            enabled: true,
            interval_seconds: None,
            auto_remove_orphaned_torrents: false,
        });
        app.spec.admin_credentials = Some(servarr_crds::AdminCredentialsSpec {
            secret_name: "tx-admin-creds".into(),
        });
        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());

        let access = resolve_transmission_access(&client, &app, "test", &mock_server.uri()).await;
        assert!(
            access.as_ref().is_ok_and(|a| a.credentials_incomplete),
            "expected a resolved access with credentials_incomplete=true, got {access:?}"
        );

        let cond = check_download_client_health(&app, &recorder, &obj_ref, Some(&access)).await;

        let cond = cond.expect("a partial credential read must still surface a condition");
        assert_eq!(cond.condition_type, condition_types::DOWNLOAD_DATA_HEALTHY);
        assert_eq!(cond.status, "Unknown");
        assert_eq!(cond.reason, "CredentialReadError");

        // No RPC call to Transmission should ever have been attempted.
        let events = event_post_bodies(&mock_server).await;
        assert!(
            events.is_empty(),
            "no Event should be published on a credential-read failure"
        );
    }

    #[tokio::test]
    async fn check_download_client_health_fails_closed_on_total_credential_read_failure() {
        // adminCredentials is configured, but the secret doesn't exist at all (deleted,
        // renamed, RBAC revoked) -- both username and password reads fail, landing back at
        // (None, None). Must still fail closed, not be mistaken for "adminCredentials unset".
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;
        // Deliberately no mount_secret_mock call -- the GET 404s.

        let mut app = make_test_app("my-transmission", "test", AppType::Transmission);
        app.spec.api_health_check = Some(servarr_crds::ApiHealthCheckSpec {
            enabled: true,
            interval_seconds: None,
            auto_remove_orphaned_torrents: false,
        });
        app.spec.admin_credentials = Some(servarr_crds::AdminCredentialsSpec {
            secret_name: "tx-admin-creds".into(),
        });
        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());

        let access = resolve_transmission_access(&client, &app, "test", &mock_server.uri()).await;
        assert!(
            access.as_ref().is_ok_and(|a| a.credentials_incomplete),
            "expected credentials_incomplete=true on total read failure, got {access:?}"
        );

        let cond = check_download_client_health(&app, &recorder, &obj_ref, Some(&access)).await;

        let cond = cond.expect("a total credential read failure must still surface a condition");
        assert_eq!(cond.status, "Unknown");
        assert_eq!(cond.reason, "CredentialReadError");

        let events = event_post_bodies(&mock_server).await;
        assert!(
            events.is_empty(),
            "no Event should be published on a credential-read failure"
        );
    }

    // ---- transmission_access is shared across both health checks (#499) ----

    #[tokio::test]
    async fn transmission_access_is_shared_between_health_checks() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;

        // adminCredentials secret — read once by resolve_transmission_access, reused by both
        // checks (2 Secret GETs total, not 4).
        mount_secret_mock(
            &mock_server,
            "test",
            "tx-admin-creds",
            json!({"username": "YWRtaW4=", "password": "c2VjcmV0"}),
        )
        .await;
        // apiKeySecret — only needed to pass check_api_health's generic per-app-type gate;
        // its content is unused by the Transmission arm.
        mount_secret_mock(
            &mock_server,
            "test",
            "tx-api-key",
            json!({"api-key": "dW51c2Vk"}),
        )
        .await;

        // Only the first RPC call on the shared client should trigger the session-ID
        // handshake -- if the client were rebuilt for the second check, it would handshake
        // again, and this `.expect(1)` would fail when the mock server is checked on drop.
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .respond_with(
                ResponseTemplate::new(409)
                    .append_header("X-Transmission-Session-Id", "sess-shared"),
            )
            .up_to_n_times(1)
            .expect(1)
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "session-get"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {"version": "4.0.0"}
            })))
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-get"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {"torrents": []}
            })))
            .mount(&mock_server)
            .await;

        let mut app = make_test_app("my-transmission", "test", AppType::Transmission);
        app.spec.api_health_check = Some(servarr_crds::ApiHealthCheckSpec {
            enabled: true,
            interval_seconds: None,
            auto_remove_orphaned_torrents: false,
        });
        app.spec.admin_credentials = Some(servarr_crds::AdminCredentialsSpec {
            secret_name: "tx-admin-creds".into(),
        });
        app.spec.api_key_secret = Some("tx-api-key".into());
        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());

        let access = resolve_transmission_access(&client, &app, "test", &mock_server.uri()).await;
        assert!(access.is_ok(), "expected access to resolve, got {access:?}");

        let (health_cond, _update_cond) =
            check_api_health(&client, &app, None, Some(&access), None).await;
        assert_eq!(
            health_cond.map(|c| c.status),
            Some("True".to_string()),
            "expected the shared client's session-get to succeed"
        );

        let download_cond =
            check_download_client_health(&app, &recorder, &obj_ref, Some(&access)).await;
        assert_eq!(
            download_cond.map(|c| c.reason),
            Some("NoStaleData".to_string()),
            "expected the shared client's torrent-get to succeed with no stale torrents"
        );
    }

    // ---- check_api_health: apiKeySecret is only required by the arms that use it (#509) ----

    #[tokio::test]
    async fn transmission_health_check_without_api_key_secret_reports_healthy() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;

        // adminCredentials secret — lets resolve_transmission_access build an authenticated
        // client. Deliberately no apiKeySecret: the Transmission arm must depend only on
        // apiHealthCheck.enabled (#509).
        mount_secret_mock(
            &mock_server,
            "test",
            "tx-admin-creds",
            json!({"username": "YWRtaW4=", "password": "c2VjcmV0"}),
        )
        .await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "session-get"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {"version": "4.0.0"}
            })))
            .mount(&mock_server)
            .await;

        let mut app = make_test_app("my-transmission", "test", AppType::Transmission);
        app.spec.api_health_check = Some(servarr_crds::ApiHealthCheckSpec {
            enabled: true,
            interval_seconds: None,
            auto_remove_orphaned_torrents: false,
        });
        app.spec.admin_credentials = Some(servarr_crds::AdminCredentialsSpec {
            secret_name: "tx-admin-creds".into(),
        });
        // No api_key_secret set.

        let access = resolve_transmission_access(&client, &app, "test", &mock_server.uri()).await;
        assert!(access.is_ok(), "expected access to resolve, got {access:?}");

        let (health_cond, _update_cond) =
            check_api_health(&client, &app, None, Some(&access), None).await;
        assert_eq!(
            health_cond.map(|c| c.status),
            Some("True".to_string()),
            "Transmission must get an APP_HEALTHY condition without apiKeySecret (#509)"
        );
    }

    #[tokio::test]
    async fn servarr_health_check_without_api_key_secret_reports_nothing() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.api_health_check = Some(servarr_crds::ApiHealthCheckSpec {
            enabled: true,
            interval_seconds: None,
            auto_remove_orphaned_torrents: false,
        });
        // No api_key_secret set.

        let (health_cond, _update_cond) = check_api_health(&client, &app, None, None, None).await;
        assert_eq!(
            health_cond.map(|c| c.status),
            None,
            "Sonarr still requires apiKeySecret for a health condition (#509 preserves this)"
        );
    }

    // ---- transmission_verify_client reuses the shared client (#508) ----

    #[tokio::test]
    async fn transmission_verify_client_reuses_shared_client() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        mount_secret_mock(
            &mock_server,
            "test",
            "tx-admin-creds",
            json!({"username": "YWRtaW4=", "password": "c2VjcmV0"}),
        )
        .await;
        // The session-ID handshake fires exactly once, when the shared client is primed. If
        // the verify client were built fresh, it would handshake a second time and this
        // `.expect(1)` would fail when the mock server is checked on drop (#508).
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .respond_with(
                ResponseTemplate::new(409)
                    .append_header("X-Transmission-Session-Id", "sess-shared"),
            )
            .up_to_n_times(1)
            .expect(1)
            .mount(&mock_server)
            .await;
        // session-get only succeeds when it echoes the shared client's cached session ID — a
        // fresh client would send no header and fail to match, so this proves the verify path
        // returned the shared client (#508).
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "session-get"}),
            ))
            .and(header("X-Transmission-Session-Id", "sess-shared"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {"version": "4.0.0"}
            })))
            .mount(&mock_server)
            .await;

        let mut app = make_test_app("my-transmission", "test", AppType::Transmission);
        app.spec.admin_credentials = Some(servarr_crds::AdminCredentialsSpec {
            secret_name: "tx-admin-creds".into(),
        });

        let access = resolve_transmission_access(&client, &app, "test", &mock_server.uri()).await;
        assert!(access.is_ok(), "expected access to resolve, got {access:?}");

        // Prime the shared client's session-ID cache (handshake #1).
        access.as_ref().unwrap().client.session_get().await.unwrap();

        // The verify client must be the shared client: its session_get reuses the cached
        // header and succeeds without a second handshake.
        let verify =
            transmission_verify_client(Some(&access), &mock_server.uri(), "admin", "secret")
                .unwrap();
        verify.session_get().await.unwrap();
    }

    #[tokio::test]
    async fn transmission_verify_client_builds_fresh_when_access_unusable() {
        // None, Some(Err(_)), and a credentials_incomplete access all fall through to the
        // fresh-build arm. Each must yield a client that authenticates with the *argument*
        // creds (user:pass), not whatever the shared access carried — that is the property
        // that distinguishes a fresh build from a reuse (#508).
        let mock_server = MockServer::start().await;

        // session-get only succeeds when the request carries both the handshake's session ID
        // and the fresh-build creds; a reused shared client (different Authorization header)
        // or an unprimed fresh client would fail to match.
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "session-get"}),
            ))
            .and(header("X-Transmission-Session-Id", "sess-fresh"))
            .and(header("Authorization", "Basic dXNlcjpwYXNz"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {"version": "4.0.0"}
            })))
            .mount(&mock_server)
            .await;
        // One handshake per fresh client built below (3 total); the session-get mock above is
        // mounted first and its header constraints route the retries there, not here.
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .respond_with(
                ResponseTemplate::new(409).append_header("X-Transmission-Session-Id", "sess-fresh"),
            )
            .up_to_n_times(3)
            .mount(&mock_server)
            .await;

        // None -> fresh build.
        let none_client =
            transmission_verify_client(None, &mock_server.uri(), "user", "pass").unwrap();
        none_client.session_get().await.unwrap();

        // Some(Err(_)) -> fresh build.
        let broken_access: Result<TransmissionAccess, String> = Err("kube: broken".to_string());
        let err_client =
            transmission_verify_client(Some(&broken_access), &mock_server.uri(), "user", "pass")
                .unwrap();
        err_client.session_get().await.unwrap();

        // credentials_incomplete -> fresh build (never a reuse of the unauthenticated shared
        // client, which must stay untrusted on the health path).
        let incomplete = TransmissionAccess {
            client: servarr_api::TransmissionClient::new(&mock_server.uri(), None).unwrap(),
            credentials_incomplete: true,
            credentials_error: None,
        };
        let incomplete_client =
            transmission_verify_client(Some(&Ok(incomplete)), &mock_server.uri(), "user", "pass")
                .unwrap();
        incomplete_client.session_get().await.unwrap();
    }

    // ---- apiHealthCheck.intervalSeconds throttle (#506) ----

    #[test]
    fn is_health_poll_throttled_within_interval() {
        let now = chrono_now();
        let recent = (chrono::Utc::now() - chrono::Duration::seconds(30))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let existing = Condition {
            condition_type: condition_types::APP_HEALTHY.to_string(),
            status: "True".to_string(),
            reason: "Healthy".to_string(),
            message: "API responded healthy".to_string(),
            last_transition_time: recent,
        };
        assert!(is_health_poll_throttled(
            Some(&existing),
            Some(60),
            &now,
            CorruptTimestampPolicy::FailOpen
        ));
    }

    #[test]
    fn is_health_poll_throttled_outside_interval() {
        let now = chrono_now();
        let stale = (chrono::Utc::now() - chrono::Duration::seconds(120))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let existing = Condition {
            condition_type: condition_types::APP_HEALTHY.to_string(),
            status: "True".to_string(),
            reason: "Healthy".to_string(),
            message: "API responded healthy".to_string(),
            last_transition_time: stale,
        };
        assert!(!is_health_poll_throttled(
            Some(&existing),
            Some(60),
            &now,
            CorruptTimestampPolicy::FailOpen
        ));
    }

    #[test]
    fn is_health_poll_throttled_defaults_to_60_seconds_when_omitted() {
        let now = chrono_now();
        let within_default = (chrono::Utc::now() - chrono::Duration::seconds(30))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let existing = Condition {
            condition_type: condition_types::APP_HEALTHY.to_string(),
            status: "True".to_string(),
            reason: "Healthy".to_string(),
            message: "API responded healthy".to_string(),
            last_transition_time: within_default,
        };
        // interval omitted → default 60s window, so a 30s-old condition is still throttled.
        assert!(is_health_poll_throttled(
            Some(&existing),
            None,
            &now,
            CorruptTimestampPolicy::FailOpen
        ));
    }

    #[test]
    fn is_health_poll_throttled_never_throttles_without_existing_or_bad_timestamp() {
        let now = chrono_now();
        assert!(!is_health_poll_throttled(
            None,
            Some(60),
            &now,
            CorruptTimestampPolicy::FailOpen
        ));

        let bad = Condition {
            condition_type: condition_types::APP_HEALTHY.to_string(),
            status: "True".to_string(),
            reason: "Healthy".to_string(),
            message: "API responded healthy".to_string(),
            last_transition_time: "not-a-timestamp".to_string(),
        };
        assert!(!is_health_poll_throttled(
            Some(&bad),
            Some(60),
            &now,
            CorruptTimestampPolicy::FailOpen
        ));

        // intervalSeconds: 0 means "poll on every reconcile" — never throttled.
        let zero = Condition {
            condition_type: condition_types::APP_HEALTHY.to_string(),
            status: "True".to_string(),
            reason: "Healthy".to_string(),
            message: "API responded healthy".to_string(),
            last_transition_time: now.clone(),
        };
        assert!(!is_health_poll_throttled(
            Some(&zero),
            Some(0),
            &now,
            CorruptTimestampPolicy::FailOpen
        ));
    }

    // ---- #519: fail_open caller control on a corrupt lastTransitionTime ----

    #[test]
    fn is_health_poll_throttled_fails_closed_on_bad_timestamp_when_requested() {
        let now = chrono_now();
        let bad = Condition {
            condition_type: condition_types::DOWNLOAD_DATA_HEALTHY.to_string(),
            status: "True".to_string(),
            reason: "NoStaleData".to_string(),
            message: "No torrents reporting missing data".to_string(),
            last_transition_time: "not-a-timestamp".to_string(),
        };
        // Destructive callers pass fail_open: false and must treat a corrupt timestamp as
        // throttled, preserving the last-good condition instead of re-running unthrottled.
        assert!(is_health_poll_throttled(
            Some(&bad),
            Some(60),
            &now,
            CorruptTimestampPolicy::FailClosed
        ));
        // Read-only callers keep the lenient default: run the poll despite bad data.
        assert!(!is_health_poll_throttled(
            Some(&bad),
            Some(60),
            &now,
            CorruptTimestampPolicy::FailOpen
        ));
    }

    #[test]
    fn is_health_poll_throttled_missing_condition_ignores_fail_open() {
        let now = chrono_now();
        // No prior condition at all (first-ever reconcile) is not a "corrupt state" —
        // it must always run the poll regardless of the caller's fail_open policy.
        assert!(!is_health_poll_throttled(
            None,
            Some(60),
            &now,
            CorruptTimestampPolicy::FailClosed
        ));
        assert!(!is_health_poll_throttled(
            None,
            Some(60),
            &now,
            CorruptTimestampPolicy::FailOpen
        ));
    }

    #[test]
    fn is_health_poll_throttled_does_not_freeze_non_true_conditions() {
        let now = chrono_now();
        let recent = (chrono::Utc::now() - chrono::Duration::seconds(30))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);

        // A "False" condition (MissingDataDetected, credential-read error) must never be
        // frozen: re-poll on the next reconcile so recovery is detected promptly instead
        // of waiting out the interval.
        let false_cond = Condition {
            condition_type: condition_types::DOWNLOAD_DATA_HEALTHY.to_string(),
            status: "False".to_string(),
            reason: "MissingDataDetected".to_string(),
            message: "stale torrents still missing".to_string(),
            last_transition_time: recent.clone(),
        };
        assert!(!is_health_poll_throttled(
            Some(&false_cond),
            Some(3600),
            &now,
            CorruptTimestampPolicy::FailOpen
        ));

        // Same for "Unknown" — never a positive assertion, never rate-limited.
        let unknown_cond = Condition {
            condition_type: condition_types::APP_HEALTHY.to_string(),
            status: "Unknown".to_string(),
            reason: "ClientBuildError".to_string(),
            message: "could not reach the API".to_string(),
            last_transition_time: recent,
        };
        assert!(!is_health_poll_throttled(
            Some(&unknown_cond),
            Some(3600),
            &now,
            CorruptTimestampPolicy::FailOpen
        ));
    }

    #[test]
    fn is_health_poll_throttled_fails_open_on_future_timestamp() {
        let now = chrono_now();
        let future = (chrono::Utc::now() + chrono::Duration::hours(2))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let existing = Condition {
            condition_type: condition_types::APP_HEALTHY.to_string(),
            status: "True".to_string(),
            reason: "Healthy".to_string(),
            message: "API responded healthy".to_string(),
            last_transition_time: future,
        };
        // A future-dated lastTransitionTime (clock skew, hand-edit) must not freeze the
        // poll — not even at intervalSeconds: 0, where `current < last` would otherwise
        // throttle on every reconcile until the future passes.
        assert!(!is_health_poll_throttled(
            Some(&existing),
            Some(0),
            &now,
            CorruptTimestampPolicy::FailOpen
        ));
        assert!(!is_health_poll_throttled(
            Some(&existing),
            Some(3600),
            &now,
            CorruptTimestampPolicy::FailOpen
        ));
    }

    // Property tests for the throttle's documented invariants (see is_health_poll_throttled):
    // if a poll is throttled, the condition is a positive "True" assertion whose
    // lastTransitionTime is parseable, not in the future, and inside the interval window;
    // the function never panics on arbitrary (CRD/attacker-shaped) input.
    mod throttle_proptests {
        use super::*;
        use proptest::prelude::*;

        fn any_policy() -> impl Strategy<Value = CorruptTimestampPolicy> {
            proptest::sample::select(&[
                CorruptTimestampPolicy::FailOpen,
                CorruptTimestampPolicy::FailClosed,
            ])
        }

        proptest! {
            #[test]
            fn only_throttles_healthy_within_window(
                status in proptest::sample::select(&["True", "False", "Unknown"]),
                offset_secs in -7_200i64..=7_200i64,
                interval in 0u32..=3_600u32,
                policy in any_policy(),
            ) {
                let now = chrono::Utc::now();
                let last = (now + chrono::Duration::seconds(offset_secs))
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                let now_str = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                let existing = Condition {
                    condition_type: condition_types::APP_HEALTHY.to_string(),
                    status: status.to_string(),
                    reason: "Healthy".to_string(),
                    message: "proptest".to_string(),
                    last_transition_time: last,
                };
                let throttled =
                    is_health_poll_throttled(Some(&existing), Some(interval), &now_str, policy);
                if throttled {
                    prop_assert_eq!(status, "True", "only a positive health assertion is rate-limited");
                    prop_assert!(interval > 0, "interval 0 must never throttle");
                    prop_assert!(offset_secs <= 0, "future-dated timestamp must not throttle");
                    prop_assert!(
                        -offset_secs < i64::from(interval),
                        "throttled condition must fall inside the interval window"
                    );
                }
            }

            #[test]
            fn never_panics_on_arbitrary_input(
                last in "\\PC*",
                now in "\\PC*",
                status in "\\PC*",
                interval in 0u32..=u32::MAX,
                policy in any_policy(),
            ) {
                let existing = Condition {
                    condition_type: "AppHealthy".to_string(),
                    status,
                    reason: "r".to_string(),
                    message: "m".to_string(),
                    last_transition_time: last,
                };
                // Garbage status strings and timestamps must never panic, regardless of the
                // caller's policy.
                let _ = is_health_poll_throttled(Some(&existing), Some(interval), &now, policy);
                let _ = is_health_poll_throttled(None, Some(interval), &now, policy);
            }

            // #519 follow-up (closes the gap where the above only checked "no panic," not the
            // actual return value): a True condition with a genuinely unparseable timestamp
            // must be throttled if and only if the caller asked for FailClosed.
            #[test]
            fn corrupt_timestamp_throttled_iff_fail_closed(
                last in "\\PC*".prop_filter(
                    "must be unparseable as RFC3339",
                    |s| chrono::DateTime::parse_from_rfc3339(s).is_err()
                ),
                interval in 0u32..=3_600u32,
                policy in any_policy(),
            ) {
                let now = chrono_now();
                let existing = Condition {
                    condition_type: condition_types::APP_HEALTHY.to_string(),
                    status: "True".to_string(),
                    reason: "Healthy".to_string(),
                    message: "proptest".to_string(),
                    last_transition_time: last,
                };
                let throttled = is_health_poll_throttled(Some(&existing), Some(interval), &now, policy);
                prop_assert_eq!(
                    throttled,
                    policy == CorruptTimestampPolicy::FailClosed,
                    "an unparseable timestamp on a True condition must be throttled iff the \
                     caller requested FailClosed"
                );
            }
        }
    }

    // ---- shared throttle-test helpers (#518 code-simplifier follow-up) ----

    /// Build a single-condition `ServarrAppStatus` — the shape every throttle test below needs.
    /// `ready`/`ready_replicas`/`observed_generation` are fixed placeholders, irrelevant to
    /// throttle behavior; only the condition's own fields vary per test.
    fn status_with_condition(
        condition_type: &str,
        condition_status: &str,
        reason: &str,
        message: &str,
        last_transition_time: String,
    ) -> ServarrAppStatus {
        ServarrAppStatus {
            ready: true,
            ready_replicas: 1,
            observed_generation: 1,
            conditions: vec![Condition {
                condition_type: condition_type.to_string(),
                status: condition_status.to_string(),
                reason: reason.to_string(),
                message: message.to_string(),
                last_transition_time,
            }],
            backup_status: None,
            health_warning_count: None,
        }
    }

    /// Build a Transmission `ServarrApp` with `apiHealthCheck` (3600s interval) and
    /// `adminCredentials` (secret `tx-admin-creds`) configured — the app shape every throttle
    /// test below needs, differing only in `autoRemoveOrphanedTorrents`.
    fn transmission_app_with_health_check(auto_remove_orphaned_torrents: bool) -> ServarrApp {
        let mut app = make_test_app("my-transmission", "test", AppType::Transmission);
        app.spec.api_health_check = Some(servarr_crds::ApiHealthCheckSpec {
            enabled: true,
            interval_seconds: Some(3600),
            auto_remove_orphaned_torrents,
        });
        app.spec.admin_credentials = Some(servarr_crds::AdminCredentialsSpec {
            secret_name: "tx-admin-creds".into(),
        });
        app
    }

    #[tokio::test]
    async fn check_api_health_throttles_within_interval_seconds() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        mount_secret_mock(
            &mock_server,
            "test",
            "tx-admin-creds",
            json!({"username": "YWRtaW4=", "password": "c2VjcmV0"}),
        )
        .await;
        // If the throttle is broken, the health probe would hit session-get — the
        // `.expect(0)` fails the mock server verify and catches the regression.
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "session-get"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {"version": "4.0.0"}
            })))
            .expect(0)
            .mount(&mock_server)
            .await;

        // Existing APP_HEALTHY condition from a poll moments ago — still inside the 3600s
        // window, so the probe must be skipped and the condition reused unchanged.
        let recent = chrono_now();
        let mut app = transmission_app_with_health_check(false);
        app.status = Some(status_with_condition(
            condition_types::APP_HEALTHY,
            "True",
            "Healthy",
            "API responded healthy",
            recent.clone(),
        ));

        let access = resolve_transmission_access(&client, &app, "test", &mock_server.uri()).await;
        assert!(access.is_ok(), "expected access to resolve, got {access:?}");

        let (health_cond, update_cond) =
            check_api_health(&client, &app, None, Some(&access), None).await;
        assert_eq!(
            health_cond.map(|c| c.last_transition_time),
            Some(recent),
            "throttled poll must reuse the existing APP_HEALTHY condition unchanged"
        );
        assert!(
            update_cond.is_none(),
            "no existing update condition to preserve, so none is reported"
        );
        mock_server.verify().await;
    }

    #[tokio::test]
    async fn check_api_health_polls_when_interval_elapsed() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        mount_secret_mock(
            &mock_server,
            "test",
            "tx-admin-creds",
            json!({"username": "YWRtaW4=", "password": "c2VjcmV0"}),
        )
        .await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "session-get"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {"version": "4.0.0"}
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        // Existing condition from 2 hours ago — outside the 3600s window, so the poll runs.
        let stale = (chrono::Utc::now() - chrono::Duration::hours(2))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let mut app = transmission_app_with_health_check(false);
        app.status = Some(status_with_condition(
            condition_types::APP_HEALTHY,
            "True",
            "Healthy",
            "API responded healthy",
            stale.clone(),
        ));

        let access = resolve_transmission_access(&client, &app, "test", &mock_server.uri()).await;
        assert!(access.is_ok(), "expected access to resolve, got {access:?}");

        let (health_cond, _update_cond) =
            check_api_health(&client, &app, None, Some(&access), None).await;
        let health = health_cond.expect("elapsed interval must re-run the health poll");
        assert_eq!(health.status, "True");
        assert_ne!(
            health.last_transition_time, stale,
            "poll must produce a fresh condition, not reuse the stale one"
        );
        mock_server.verify().await;
    }

    #[tokio::test]
    async fn check_download_client_health_throttles_within_interval_seconds() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        mount_secret_mock(
            &mock_server,
            "test",
            "tx-admin-creds",
            json!({"username": "YWRtaW4=", "password": "c2VjcmV0"}),
        )
        .await;
        // If the throttle is broken, the destructive self-heal would run torrent-get — the
        // `.expect(0)` fails the mock server verify and catches the regression.
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-get"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {"torrents": []}
            })))
            .expect(0)
            .mount(&mock_server)
            .await;

        // the destructive opt-in (true) must be throttled too
        let mut app = transmission_app_with_health_check(true);
        let recent = chrono_now();
        app.status = Some(status_with_condition(
            condition_types::DOWNLOAD_DATA_HEALTHY,
            "True",
            "NoStaleData",
            "No torrents reporting missing data",
            recent.clone(),
        ));

        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());

        // transmission_access is deliberately None here — the throttle must skip the pass
        // before it is ever consulted.
        let cond = check_download_client_health(&app, &recorder, &obj_ref, None).await;
        assert_eq!(
            cond.map(|c| c.last_transition_time),
            Some(recent),
            "throttled self-heal must reuse the existing DOWNLOAD_DATA_HEALTHY condition unchanged"
        );
        mock_server.verify().await;
    }

    // #519: a corrupt/unparseable lastTransitionTime must fail CLOSED on this destructive path
    // (treated as throttled), not open (which would re-run torrent-verify/torrent-remove on
    // every reconcile against a hand-edited or older-operator-written status).
    #[tokio::test]
    async fn check_download_client_health_fails_closed_on_corrupt_last_transition_time() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        mount_secret_mock(
            &mock_server,
            "test",
            "tx-admin-creds",
            json!({"username": "YWRtaW4=", "password": "c2VjcmV0"}),
        )
        .await;
        // If the fail-closed hardening is broken, the destructive self-heal would run
        // torrent-get despite the corrupt timestamp — `.expect(0)` catches the regression.
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-get"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {"torrents": []}
            })))
            .expect(0)
            .mount(&mock_server)
            .await;

        let mut app = transmission_app_with_health_check(true);
        app.status = Some(status_with_condition(
            condition_types::DOWNLOAD_DATA_HEALTHY,
            "True",
            "NoStaleData",
            "No torrents reporting missing data",
            "not-a-timestamp".to_string(),
        ));

        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());

        let cond = check_download_client_health(&app, &recorder, &obj_ref, None)
            .await
            .expect("fail-closed skip must still report a condition");
        // The corrupt timestamp is repaired (set to now) rather than re-persisted verbatim —
        // otherwise the destructive pass would stay wedged forever (every future reconcile
        // hits the same unparseable value and fails closed again). Repairing it means this
        // reconcile skips the destructive pass exactly once, then normal elapsed-time
        // throttling resumes on a valid timestamp.
        assert_eq!(cond.status, "True");
        assert_eq!(cond.reason, "NoStaleData");
        assert_ne!(
            cond.last_transition_time, "not-a-timestamp",
            "corrupt timestamp must be repaired to a fresh, parseable value so the \
             destructive path can self-heal on a later reconcile instead of being wedged"
        );
        assert!(
            chrono::DateTime::parse_from_rfc3339(&cond.last_transition_time).is_ok(),
            "repaired timestamp must be valid RFC3339"
        );
        mock_server.verify().await;
    }

    #[tokio::test]
    async fn check_download_client_health_holds_back_unmounted_directory() {
        // Both torrents share a directory and both report a local error. Neither may be verified
        // or removed, and the condition names the unavailable directory (#840).
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_secret_mock(
            &mock_server,
            "test",
            "tx-admin-creds",
            json!({"username": "YWRtaW4=", "password": "c2VjcmV0"}),
        )
        .await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-get"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {"torrents": [
                    {"id": 1, "name": "a", "error": 3, "errorString": "No data found!", "status": 0,
                     "hashString": "hash-1", "percentDone": 0.0, "downloadDir": "/mnt/a"},
                    {"id": 2, "name": "b", "error": 3, "errorString": "No data found!", "status": 0,
                     "hashString": "hash-2", "percentDone": 0.0, "downloadDir": "/mnt/a/"}
                ]}
            })))
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-verify"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success", "arguments": {}
            })))
            .expect(0)
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-remove"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success", "arguments": {}
            })))
            .expect(0)
            .mount(&mock_server)
            .await;

        let mut app = transmission_app_with_health_check(true);
        app.status = None;
        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());
        let access = resolve_transmission_access(&client, &app, "test", &mock_server.uri()).await;
        assert!(access.is_ok(), "expected access to resolve, got {access:?}");

        let cond = check_download_client_health(&app, &recorder, &obj_ref, Some(&access)).await;
        let cond = cond.expect("a fresh pass must produce a condition");
        assert_eq!(cond.status, "False");
        assert_eq!(cond.reason, "DownloadDirUnavailable");
    }

    #[tokio::test]
    async fn check_download_client_health_reports_missing_hash_instead_of_all_clear() {
        // A torrent with missing data and no hashString cannot be verified. The pass must not
        // report "NoStaleData" for it (#840 review).
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_secret_mock(
            &mock_server,
            "test",
            "tx-admin-creds",
            json!({"username": "YWRtaW4=", "password": "c2VjcmV0"}),
        )
        .await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-get"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {"torrents": [
                    {"id": 7, "name": "x", "error": 3, "errorString": "No data found!", "status": 0,
                     "percentDone": 0.0, "downloadDir": "/mnt/b"}
                ]}
            })))
            .mount(&mock_server)
            .await;

        let mut app = transmission_app_with_health_check(true);
        app.status = None;
        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());
        let access = resolve_transmission_access(&client, &app, "test", &mock_server.uri()).await;
        assert!(access.is_ok(), "expected access to resolve, got {access:?}");

        let cond = check_download_client_health(&app, &recorder, &obj_ref, Some(&access)).await;
        let cond = cond.expect("a fresh pass must produce a condition");
        assert_eq!(cond.status, "Unknown");
        assert_eq!(cond.reason, "MissingHashString");
    }

    #[tokio::test]
    async fn check_download_client_health_keeps_missing_hash_when_other_torrents_recover() {
        // A torrent with no hashString must still surface when another stale torrent
        // recovers after verify, so the pass cannot report a True condition (#840 review).
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_secret_mock(
            &mock_server,
            "test",
            "tx-admin-creds",
            json!({"username": "YWRtaW4=", "password": "c2VjcmV0"}),
        )
        .await;
        // First torrent-get: one stale torrent with a hash, one with none, one healthy sibling
        // in the same directory so the directory is not held back.
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-get"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {"torrents": [
                    {"id": 7, "name": "a", "error": 3, "errorString": "No data found!", "status": 0,
                     "hashString": "h7", "percentDone": 0.0, "downloadDir": "/mnt/a"},
                    {"id": 8, "name": "b", "error": 3, "errorString": "No data found!", "status": 0,
                     "hashString": "", "percentDone": 0.0, "downloadDir": "/mnt/a"},
                    {"id": 9, "name": "c", "error": 0, "errorString": "", "status": 6,
                     "hashString": "h9", "percentDone": 1.0, "downloadDir": "/mnt/a"}
                ]}
            })))
            .up_to_n_times(1)
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-verify"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "result": "success", "arguments": {}
            })))
            .mount(&mock_server)
            .await;
        // Poll after verify: the stale torrent has recovered.
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-get"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {"torrents": [
                    {"id": 7, "name": "a", "error": 0, "errorString": "", "status": 0,
                     "hashString": "h7", "percentDone": 1.0, "downloadDir": "/mnt/a"}
                ]}
            })))
            .mount(&mock_server)
            .await;

        let mut app = transmission_app_with_health_check(true);
        app.status = None;
        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());
        let access = resolve_transmission_access(&client, &app, "test", &mock_server.uri()).await;

        let cond = check_download_client_health(&app, &recorder, &obj_ref, Some(&access)).await;
        let cond = cond.expect("a fresh pass must produce a condition");
        assert_ne!(
            cond.status, "True",
            "missing hash must not read as recovered"
        );
        assert_eq!(cond.reason, "MissingHashString");
    }

    #[tokio::test]
    async fn check_download_client_health_polls_when_interval_elapsed() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        mount_secret_mock(
            &mock_server,
            "test",
            "tx-admin-creds",
            json!({"username": "YWRtaW4=", "password": "c2VjcmV0"}),
        )
        .await;
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "torrent-get"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {"torrents": []}
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        // Existing condition from 2 hours ago — outside the 3600s window, so the pass runs.
        let stale = (chrono::Utc::now() - chrono::Duration::hours(2))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let mut app = transmission_app_with_health_check(true);
        app.status = Some(status_with_condition(
            condition_types::DOWNLOAD_DATA_HEALTHY,
            "True",
            "NoStaleData",
            "No torrents reporting missing data",
            stale.clone(),
        ));

        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());

        let access = resolve_transmission_access(&client, &app, "test", &mock_server.uri()).await;
        assert!(access.is_ok(), "expected access to resolve, got {access:?}");

        let cond = check_download_client_health(&app, &recorder, &obj_ref, Some(&access)).await;
        let cond = cond.expect("elapsed interval must re-run the self-heal pass");
        assert_eq!(cond.status, "True");
        assert_eq!(cond.reason, "NoStaleData");
        assert_ne!(
            cond.last_transition_time, stale,
            "self-heal must produce a fresh condition, not reuse the stale one"
        );
        mock_server.verify().await;
    }

    // ---- #517: sync_admin_credentials' Transmission RPC must NEVER be throttled ----

    #[tokio::test]
    async fn sync_admin_credentials_transmission_always_attempts_even_with_fresh_condition() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        mount_secret_mock(
            &mock_server,
            "test",
            "tx-admin-creds",
            json!({"username": "YWRtaW4=", "password": "c2VjcmV0"}),
        )
        .await;
        // If a throttle wrongly skipped this RPC, `.expect(1)` would fail the mock server
        // verify below.
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(body_partial_json(
                serde_json::json!({"method": "session-get"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": "success",
                "arguments": {}
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        // Regression guard for #517: a *very recent* ADMIN_CREDENTIALS_CONFIGURED condition,
        // with a long intervalSeconds, is exactly the combination that would have been wrongly
        // throttled by a naive time-based gate -- and exactly the case a pod restart produces,
        // since the LSIO base image resets Transmission's auth on every container start
        // regardless of how "fresh" the last successful sync looked.
        let mut app = transmission_app_with_health_check(false);
        app.status = Some(status_with_condition(
            condition_types::ADMIN_CREDENTIALS_CONFIGURED,
            "True",
            "Configured",
            "Admin credentials applied successfully",
            chrono_now(),
        ));

        let mock_uri = mock_server.uri();
        let cond = sync_admin_credentials(&client, &app, Some(&mock_uri), None, None)
            .await
            .expect("sync must always attempt, never return None for a throttle skip");
        assert_eq!(
            cond.status, "False",
            "the mock asks for no credentials, so the fresh condition must not be kept"
        );
        mock_server.verify().await;
    }

    // ---- json_is_subset ----

    #[test]
    fn json_is_subset_both_empty_objects() {
        assert!(json_is_subset(&json!({}), &json!({})));
    }

    #[test]
    fn json_is_subset_extra_keys_in_actual() {
        assert!(json_is_subset(&json!({"a": 1}), &json!({"a": 1, "b": 2})));
    }

    #[test]
    fn json_is_subset_value_mismatch() {
        assert!(!json_is_subset(&json!({"a": 1}), &json!({"a": 2})));
    }

    #[test]
    fn json_is_subset_missing_key_in_actual() {
        assert!(!json_is_subset(&json!({"a": 1}), &json!({})));
    }

    #[test]
    fn json_is_subset_missing_false_bool_not_drift() {
        // Kubernetes omits readOnly:false from actual; desired=false must not trigger drift.
        assert!(json_is_subset(&json!({"readOnly": false}), &json!({})));
    }

    #[test]
    fn json_is_subset_missing_true_bool_is_drift() {
        assert!(!json_is_subset(&json!({"readOnly": true}), &json!({})));
    }

    #[test]
    fn json_is_subset_missing_zero_int_not_drift() {
        assert!(json_is_subset(&json!({"port": 0}), &json!({})));
    }

    #[test]
    fn json_is_subset_missing_nonzero_int_is_drift() {
        assert!(!json_is_subset(&json!({"port": 8080}), &json!({})));
    }

    #[test]
    fn json_is_subset_nested_objects_extra_keys() {
        assert!(json_is_subset(
            &json!({"a": {"b": 1}}),
            &json!({"a": {"b": 1, "c": 2}})
        ));
    }

    #[test]
    fn json_is_subset_arrays_same() {
        assert!(json_is_subset(&json!([1, 2, 3]), &json!([1, 2, 3])));
    }

    #[test]
    fn json_is_subset_arrays_different_lengths() {
        assert!(!json_is_subset(&json!([1, 2]), &json!([1, 2, 3])));
    }

    #[test]
    fn json_is_subset_arrays_different_values() {
        assert!(!json_is_subset(&json!([1, 2, 3]), &json!([1, 2, 4])));
    }

    #[test]
    fn json_is_subset_null_vs_null() {
        assert!(json_is_subset(&json!(null), &json!(null)));
    }

    #[test]
    fn json_is_subset_string_equality() {
        assert!(json_is_subset(&json!("hello"), &json!("hello")));
    }

    #[test]
    fn json_is_subset_string_inequality() {
        assert!(!json_is_subset(&json!("hello"), &json!("world")));
    }

    #[test]
    fn json_is_subset_number_equality() {
        assert!(json_is_subset(&json!(42), &json!(42)));
    }

    #[test]
    fn json_is_subset_mixed_types() {
        assert!(!json_is_subset(&json!(1), &json!("1")));
    }

    #[test]
    fn json_is_subset_deeply_nested_match() {
        let desired = json!({"a": {"b": {"c": {"d": 1}}}});
        let actual = json!({"a": {"b": {"c": {"d": 1, "e": 2}, "f": 3}}, "g": 4});
        assert!(json_is_subset(&desired, &actual));
    }

    #[test]
    fn json_is_subset_deeply_nested_mismatch() {
        let desired = json!({"a": {"b": {"c": {"d": 1}}}});
        let actual = json!({"a": {"b": {"c": {"d": 99}}}});
        assert!(!json_is_subset(&desired, &actual));
    }

    // ---- json_diff_paths ----

    #[test]
    fn json_diff_paths_both_empty_objects() {
        let result = json_diff_paths(&json!({}), &json!({}), String::new());
        assert!(result.is_empty());
    }

    #[test]
    fn json_diff_paths_missing_key() {
        let result = json_diff_paths(&json!({"key": 1}), &json!({}), String::new());
        assert_eq!(result, vec!["key: missing in actual"]);
    }

    #[test]
    fn json_diff_paths_different_value() {
        let result = json_diff_paths(&json!({"key": 1}), &json!({"key": 2}), String::new());
        assert_eq!(result, vec!["key: 1 vs 2"]);
    }

    #[test]
    fn json_diff_paths_nested_difference() {
        let result = json_diff_paths(
            &json!({"parent": {"child": 1}}),
            &json!({"parent": {"child": 2}}),
            String::new(),
        );
        assert_eq!(result, vec!["parent.child: 1 vs 2"]);
    }

    #[test]
    fn json_diff_paths_array_length_mismatch() {
        let result = json_diff_paths(&json!({"a": [1, 2]}), &json!({"a": [1]}), String::new());
        assert_eq!(result, vec!["a: array length 2 vs 1"]);
    }

    #[test]
    fn json_diff_paths_array_element_difference() {
        let result = json_diff_paths(&json!({"a": [1, 2]}), &json!({"a": [1, 3]}), String::new());
        assert_eq!(result, vec!["a[1]: 2 vs 3"]);
    }

    #[test]
    fn json_diff_paths_multiple_differences() {
        let result = json_diff_paths(
            &json!({"a": 1, "b": 2}),
            &json!({"a": 10, "b": 20}),
            String::new(),
        );
        assert_eq!(result.len(), 2);
        assert!(result.contains(&"a: 1 vs 10".to_string()));
        assert!(result.contains(&"b: 2 vs 20".to_string()));
    }

    #[test]
    fn json_diff_paths_root_path_empty_no_leading_dot() {
        let result = json_diff_paths(&json!({"x": 1}), &json!({"x": 2}), String::new());
        // Should be "x: ..." not ".x: ..."
        assert!(result[0].starts_with("x:"));
    }

    // ---- app_type_to_kind ----

    #[test]
    fn app_type_to_kind_sonarr() {
        assert!(matches!(
            app_type_to_kind(&AppType::Sonarr),
            Some(AppKind::Sonarr)
        ));
    }

    #[test]
    fn app_type_to_kind_radarr() {
        assert!(matches!(
            app_type_to_kind(&AppType::Radarr),
            Some(AppKind::Radarr)
        ));
    }

    #[test]
    fn app_type_to_kind_lidarr() {
        assert!(matches!(
            app_type_to_kind(&AppType::Lidarr),
            Some(AppKind::Lidarr)
        ));
    }

    #[test]
    fn app_type_to_kind_prowlarr() {
        assert!(matches!(
            app_type_to_kind(&AppType::Prowlarr),
            Some(AppKind::Prowlarr)
        ));
    }

    #[test]
    fn app_type_to_kind_unsupported_returns_none() {
        assert!(app_type_to_kind(&AppType::Sabnzbd).is_none());
    }

    /// #466 drift guard: `app_type_to_kind` maps only the four Servarr v3 apps
    /// to an `AppKind`; every other `AppType` is deliberately excluded from
    /// cross-app sync. The per-variant tests above check one app each, but
    /// nothing pins the full mapping, so a new `AppType` that should (or should
    /// not) sync, or a removed arm, can drift silently. This test pins the
    /// complete mapping and checks that every `AppKind` stays reachable.
    #[test]
    fn app_type_to_kind_drift_guard() {
        let expected: Vec<(AppType, Option<AppKind>)> = vec![
            (AppType::Sonarr, Some(AppKind::Sonarr)),
            (AppType::Radarr, Some(AppKind::Radarr)),
            (AppType::Lidarr, Some(AppKind::Lidarr)),
            (AppType::Prowlarr, Some(AppKind::Prowlarr)),
            (AppType::Sabnzbd, None),
            (AppType::Transmission, None),
            (AppType::Tautulli, None),
            (AppType::Seerr, None),
            (AppType::Maintainerr, None),
            (AppType::Jackett, None),
            (AppType::Jellyfin, None),
            (AppType::Plex, None),
            (AppType::SshBastion, None),
            (AppType::Bazarr, None),
            (AppType::Subgen, None),
            (AppType::Unpackerr, None),
            (AppType::Cleanuparr, None),
            (AppType::Houndarr, None),
        ];

        for (app_type, expected_kind) in &expected {
            assert_eq!(
                app_type_to_kind(app_type),
                *expected_kind,
                "app_type_to_kind drifted for {:?}",
                app_type
            );
        }

        // Every AppKind variant must stay reachable from some AppType, so a new
        // AppKind cannot be added without a matching mapping arm.
        for kind in [
            AppKind::Sonarr,
            AppKind::Radarr,
            AppKind::Lidarr,
            AppKind::Prowlarr,
        ] {
            assert!(
                expected.iter().any(|(_, k)| *k == Some(kind)),
                "AppKind::{kind:?} is not reachable from any AppType"
            );
        }
    }

    // ---- chrono_now ----

    #[test]
    fn chrono_now_returns_valid_iso8601() {
        let now = chrono_now();
        assert!(now.contains('T'), "should contain T separator: {now}");
        assert!(now.ends_with('Z'), "should end with Z: {now}");
    }

    // ---- maybe_run_backup ----

    /// For the `Api` variant specifically, the log-safe `Display` and `public_summary()` collapse
    /// to the same status-code string — this guards that equivalence, not the log-only-vs-tenant-
    /// safe distinction (see `maybe_run_backup_secret_read_error_sanitizes_backup_status` below
    /// for that, which uses a non-`Api` `kube::Error` to force the two to actually diverge).
    #[tokio::test]
    async fn maybe_run_backup_secret_read_error_sanitizes_status_message() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.api_key_secret = Some("sonarr-api-key".into());
        app.spec.backup = Some(servarr_crds::BackupSpec {
            enabled: true,
            schedule: "0 3 * * *".into(),
            retention_count: 5,
        });

        // Secret read fails with a 403 whose message/reason echoes the secret name — must not
        // leak into the tenant-visible BackupStatus.
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-api-key"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "apiVersion": "v1",
                "kind": "Status",
                "metadata": {},
                "status": "Failure",
                "message": "secrets \"sonarr-api-key\" is forbidden: User cannot get",
                "reason": "Forbidden",
                "code": 403
            })))
            .mount(&mock_server)
            .await;

        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());

        let status = maybe_run_backup(&client, &app, &recorder, &obj_ref, None).await;

        let result = status
            .and_then(|s| s.last_backup_result)
            .expect("expected a last_backup_result for the secret-read failure");
        assert!(
            result.contains("403"),
            "should keep the status code: {result}"
        );
        assert!(
            !result.contains("sonarr-api-key"),
            "must not leak the raw API server message: {result}"
        );
    }

    // ---- print_crd ----

    #[test]
    fn print_crd_returns_ok() {
        assert!(print_crd().is_ok());
    }

    // ---- prowlarr_sync_exists ----

    #[tokio::test]
    async fn prowlarr_sync_exists_returns_true_when_prowlarr_with_sync() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        // Return a Prowlarr app with prowlarr_sync enabled
        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": {},
                "items": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "metadata": {
                        "name": "prowlarr",
                        "namespace": "test",
                        "uid": "prowl-uid",
                        "resourceVersion": "1"
                    },
                    "spec": {
                        "app": "Prowlarr",
                        "prowlarrSync": {
                            "enabled": true
                        }
                    }
                }]
            })))
            .mount(&mock_server)
            .await;

        let result = prowlarr_sync_exists(&client, "test").await;
        assert!(
            result,
            "should return true when Prowlarr with sync.enabled exists"
        );
    }

    #[tokio::test]
    async fn prowlarr_sync_exists_returns_false_when_no_prowlarr() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        // Return only a Sonarr app (no Prowlarr)
        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": {},
                "items": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "metadata": {
                        "name": "sonarr",
                        "namespace": "test",
                        "uid": "sonarr-uid",
                        "resourceVersion": "1"
                    },
                    "spec": { "app": "Sonarr" }
                }]
            })))
            .mount(&mock_server)
            .await;

        let result = prowlarr_sync_exists(&client, "test").await;
        assert!(!result, "should return false when no Prowlarr exists");
    }

    #[tokio::test]
    async fn prowlarr_sync_exists_returns_false_when_sync_disabled() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        // Prowlarr exists but sync is disabled
        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": {},
                "items": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "metadata": {
                        "name": "prowlarr",
                        "namespace": "test",
                        "uid": "prowl-uid",
                        "resourceVersion": "1"
                    },
                    "spec": {
                        "app": "Prowlarr",
                        "prowlarrSync": {
                            "enabled": false
                        }
                    }
                }]
            })))
            .mount(&mock_server)
            .await;

        let result = prowlarr_sync_exists(&client, "test").await;
        assert!(
            !result,
            "should return false when Prowlarr sync is disabled"
        );
    }

    #[tokio::test]
    async fn prowlarr_sync_exists_returns_false_on_api_error() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        // API returns 500
        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(500).set_body_json(json!({
                "apiVersion": "v1",
                "kind": "Status",
                "metadata": {},
                "status": "Failure",
                "message": "internal error",
                "reason": "InternalError",
                "code": 500
            })))
            .mount(&mock_server)
            .await;

        let result = prowlarr_sync_exists(&client, "test").await;
        assert!(!result, "should return false on API error");
    }

    // ---- Error display format ----

    #[test]
    fn error_display_kube_variant() {
        // Use FromUtf8 variant as a simple kube::Error to construct
        let invalid_bytes = vec![0xff, 0xfe];
        let utf8_err = String::from_utf8(invalid_bytes).unwrap_err();
        let kube_err = kube::Error::FromUtf8(utf8_err);
        let err = Error::Kube(kube_err);
        let display = format!("{err}");
        assert!(
            display.contains("Kubernetes API error"),
            "Kube error display should contain 'Kubernetes API error', got: {display}"
        );
    }

    #[test]
    fn error_display_serialization_variant() {
        let json_err = serde_json::from_str::<serde_json::Value>("invalid").unwrap_err();
        let err = Error::Serialization(json_err);
        let display = format!("{err}");
        assert!(
            display.contains("Serialization error"),
            "Serialization error display should contain 'Serialization error', got: {display}"
        );
    }

    #[test]
    fn error_debug_format_includes_variant_name() {
        let json_err = serde_json::from_str::<serde_json::Value>("invalid").unwrap_err();
        let err = Error::Serialization(json_err);
        let debug = format!("{err:?}");
        assert!(
            debug.contains("Serialization"),
            "Debug format should include variant name, got: {debug}"
        );
    }

    use crate::testutils::build_mock_client;

    async fn mount_secret_mock(
        mock_server: &MockServer,
        ns: &str,
        name: &str,
        data: serde_json::Value,
    ) {
        Mock::given(method("GET"))
            .and(path(format!("/api/v1/namespaces/{ns}/secrets/{name}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": { "name": name, "namespace": ns },
                "data": data
            })))
            .mount(mock_server)
            .await;
    }

    // ---- Helper: build a Recorder against a mock client ----

    pub(super) fn make_recorder(client: &Client) -> Recorder {
        Recorder::new(
            client.clone(),
            kube::runtime::events::Reporter {
                controller: "servarr-operator".into(),
                instance: None,
            },
        )
    }

    // ---- publish_event (#646): single shared helper, warns + counts on failure ----

    #[tokio::test]
    async fn publish_event_does_not_panic_when_publish_fails() {
        // No Mock mounted for the events endpoint, so the publish call fails
        // (wiremock returns 404 for any unmatched request) — publish_event
        // must warn and return, never panic.
        let mock_server = MockServer::start().await;
        let client = crate::testutils::build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);
        let obj_ref = k8s_openapi::api::core::v1::ObjectReference {
            kind: Some("ServarrApp".into()),
            name: Some("my-app".into()),
            namespace: Some("test".into()),
            uid: Some("app-uid-1".into()),
            ..Default::default()
        };

        publish_event(
            &recorder,
            &obj_ref,
            TenantEvent {
                type_: EventType::Warning,
                reason: "Test",
                note: TenantSafeMessage::new("test note"),
                action: "Test",
            },
        )
        .await;
    }

    #[tokio::test]
    async fn publish_event_increments_failure_metric_on_publish_failure() {
        let mock_server = MockServer::start().await;
        let client = crate::testutils::build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);
        let obj_ref = k8s_openapi::api::core::v1::ObjectReference {
            kind: Some("ServarrApp".into()),
            name: Some("my-app".into()),
            namespace: Some("test".into()),
            uid: Some("app-uid-1".into()),
            ..Default::default()
        };

        let before = crate::metrics::EVENT_PUBLISH_FAILURES_TOTAL
            .with_label_values(&["MetricTestReason"])
            .get();

        publish_event(
            &recorder,
            &obj_ref,
            TenantEvent {
                type_: EventType::Warning,
                reason: "MetricTestReason",
                note: TenantSafeMessage::new("test note"),
                action: "Test",
            },
        )
        .await;

        let after = crate::metrics::EVENT_PUBLISH_FAILURES_TOTAL
            .with_label_values(&["MetricTestReason"])
            .get();
        assert_eq!(after, before + 1);
    }

    // ---- update_managed_apps_gauge (#751): a failed list must not leave the gauge stale
    // with no signal that it stopped updating ----
    //
    // Both guarantees are asserted in one test because `MANAGED_APPS_LIST_FAILURES_TOTAL`
    // carries no labels -- a second test incrementing the same global counter would race
    // this one under cargo's default parallel test execution and make the +1 delta
    // unprovable (same reasoning as the shared `ReconcileSuccess` counter test below).
    #[tokio::test]
    async fn update_managed_apps_gauge_warns_and_counts_without_panicking_on_list_failure() {
        // No Mock mounted for the servarrapps list endpoint, so the call fails
        // (wiremock returns 404 for any unmatched request) — the function must
        // warn and count the failure, never panic.
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let gauge_api = Api::<ServarrApp>::namespaced(client, "test");

        let before = crate::metrics::MANAGED_APPS_LIST_FAILURES_TOTAL
            .with_label_values(&[] as &[&str])
            .get();

        update_managed_apps_gauge(&gauge_api).await;

        let after = crate::metrics::MANAGED_APPS_LIST_FAILURES_TOTAL
            .with_label_values(&[] as &[&str])
            .get();
        assert!(after > before, "before={before}, after={after}");
    }

    // The terminal ReconcileSuccess Event is advisory (#746). Two guarantees, asserted in one
    // test because both need the shared `ReconcileSuccess` counter label -- a second test on
    // the same label would race this one and make the +1 delta unprovable.
    //
    // 1. A failed publish does not fail the reconcile. `publish_reconcile_success` returns
    //    `()`, so it cannot propagate an error to the caller, and the call must not panic.
    // 2. The failure is still counted, which is what makes guarantee 1 safe and not silent.
    //
    // No Mock is mounted for the events endpoint, so wiremock answers 404 and the publish
    // fails.
    #[tokio::test]
    async fn publish_reconcile_success_is_advisory_but_counts_the_failure() {
        let mock_server = MockServer::start().await;
        let client = crate::testutils::build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);
        let obj_ref = k8s_openapi::api::core::v1::ObjectReference {
            kind: Some("ServarrApp".into()),
            name: Some("my-app".into()),
            namespace: Some("test".into()),
            uid: Some("app-uid-1".into()),
            ..Default::default()
        };

        let before = crate::metrics::EVENT_PUBLISH_FAILURES_TOTAL
            .with_label_values(&["ReconcileSuccess"])
            .get();

        publish_reconcile_success(&recorder, &obj_ref, 1.5).await;

        let after = crate::metrics::EVENT_PUBLISH_FAILURES_TOTAL
            .with_label_values(&["ReconcileSuccess"])
            .get();
        assert_eq!(
            after,
            before + 1,
            "a failed ReconcileSuccess publish must be counted, not swallowed"
        );
    }

    #[test]
    fn clamp_event_note_keeps_a_note_within_the_limit_unchanged() {
        let note = "All resources reconciled in 1.50s";
        assert_eq!(clamp_event_note(note), note);
    }

    #[test]
    fn clamp_event_note_cuts_an_oversized_note() {
        let note = "a".repeat(MAX_EVENT_NOTE_BYTES + 500);
        let clamped = clamp_event_note(&note);
        assert!(clamped.len() <= MAX_EVENT_NOTE_BYTES);
        assert!(clamped.ends_with("..."));
    }

    // The cut is measured in bytes, so a note padded with multi-byte characters is where a
    // naive slice would panic on a character boundary. An em dash is 3 bytes and appears in
    // several real notes in this file.
    #[test]
    fn clamp_event_note_cuts_on_a_character_boundary() {
        let note = "—".repeat(MAX_EVENT_NOTE_BYTES);
        let clamped = clamp_event_note(&note);
        assert!(clamped.len() <= MAX_EVENT_NOTE_BYTES);
        assert!(clamped.ends_with("..."));
    }

    use proptest::prelude::*;

    // Draw from the full `char` range, up to a length that reaches well past the byte limit.
    // A plain ".*" strategy almost never produces a string over 1024 bytes, so it exercises
    // only the pass-through arm and proves nothing about the cut.
    fn any_note() -> impl Strategy<Value = String> {
        proptest::collection::vec(any::<char>(), 0..3000)
            .prop_map(|chars| chars.into_iter().collect())
    }

    // A note guaranteed to fit. 200 characters reach 800 bytes at the 4-byte maximum per
    // character, so every draw is under the limit. Filtering `any_note()` down to this range
    // instead would reject almost every draw and abort the run.
    fn note_within_limit() -> impl Strategy<Value = String> {
        proptest::collection::vec(any::<char>(), 0..200)
            .prop_map(|chars| chars.into_iter().collect())
    }

    proptest! {
        // No note this operator can build may exceed the Events API limit, whatever the
        // input. An oversized note makes the API server reject the publish, so the tenant
        // loses the whole event. A cut through a multi-byte character panics, so this also
        // covers the character-boundary case.
        #[test]
        fn clamp_event_note_never_exceeds_the_api_limit(note in any_note()) {
            let clamped = clamp_event_note(&note);
            prop_assert!(
                clamped.len() <= MAX_EVENT_NOTE_BYTES,
                "clamped note is {} bytes, over the {MAX_EVENT_NOTE_BYTES}-byte limit",
                clamped.len()
            );
        }

        // A note that already fits must pass through byte-for-byte. Truncating a note that
        // did not need it would drop detail the tenant needs.
        #[test]
        fn clamp_event_note_is_lossless_within_the_limit(note in note_within_limit()) {
            prop_assert!(note.len() <= MAX_EVENT_NOTE_BYTES, "strategy must stay under the limit");
            prop_assert_eq!(clamp_event_note(&note), note);
        }
    }

    // ---- Helper: build a minimal ServarrApp for testing ----

    pub(super) fn make_test_app(name: &str, ns: &str, app_type: AppType) -> ServarrApp {
        use servarr_crds::ServarrAppSpec;
        let spec = ServarrAppSpec {
            app: app_type,
            ..Default::default()
        };
        let mut app = ServarrApp::new(name, spec);
        app.metadata.namespace = Some(ns.into());
        app.metadata.uid = Some("test-uid-12345".into());
        app.metadata.resource_version = Some("1".into());
        app.metadata.generation = Some(1);
        app
    }

    fn make_test_context(client: Client) -> Context {
        Context {
            client,
            image_overrides: std::collections::HashMap::new(),
            legacy_image_override_apps: std::collections::HashSet::new(),
            reporter: kube::runtime::events::Reporter {
                controller: "servarr-operator-test".into(),
                instance: None,
            },
            watch_namespace: None,
            app_api_base_override: None,
            event_publish_tasks: tokio_util::task::TaskTracker::new(),
            default_config_storage_class: None,
            operator_namespace: None,
        }
    }

    // ---- error_policy (#752): the ReconcileError Event publish must be tracked so shutdown
    // can drain it instead of risking a silent drop ----

    #[tokio::test]
    async fn error_policy_tracks_its_event_publish_task_for_shutdown_drain() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let ctx = Arc::new(make_test_context(client));
        assert_eq!(ctx.event_publish_tasks.len(), 0);

        let app = Arc::new(make_test_app("my-sonarr", "test", AppType::Sonarr));
        let error = Error::CleanupPending;
        let _action = error_policy(app, &error, ctx.clone());

        // A bare detached `tokio::spawn` (the #752 bug) would leave the tracker empty here --
        // the task would run outside it entirely, invisible to any shutdown drain. Checked
        // before yielding to the runtime (no `.await` yet on this task), so the spawned task
        // has not had a chance to run and be removed from the tracker yet.
        assert_eq!(
            ctx.event_publish_tasks.len(),
            1,
            "error_policy must register its Event publish with the tracker, not spawn it detached"
        );

        // Let the tracked task run to completion before the test ends.
        ctx.event_publish_tasks.close();
        ctx.event_publish_tasks.wait().await;
    }

    // ---- update_status tests ----

    #[tokio::test]
    async fn update_status_ready_deployment() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let app = make_test_app("my-sonarr", "test", AppType::Sonarr);

        // GET deployment returns readyReplicas=1
        Mock::given(method("GET"))
            .and(path("/apis/apps/v1/namespaces/test/deployments/my-sonarr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "apps/v1",
                "kind": "Deployment",
                "metadata": {
                    "name": "my-sonarr",
                    "namespace": "test",
                    "uid": "deploy-uid-1",
                    "resourceVersion": "100"
                },
                "spec": {
                    "selector": { "matchLabels": { "app": "my-sonarr" } },
                    "template": {
                        "metadata": { "labels": { "app": "my-sonarr" } },
                        "spec": { "containers": [{ "name": "sonarr", "image": "sonarr:latest" }] }
                    }
                },
                "status": {
                    "readyReplicas": 1,
                    "replicas": 1,
                    "availableReplicas": 1
                }
            })))
            .mount(&mock_server)
            .await;

        // Capture the PATCH status call to verify conditions
        Mock::given(method("PATCH"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps/my-sonarr/status",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrApp",
                "metadata": {
                    "name": "my-sonarr",
                    "namespace": "test",
                    "uid": "sa-uid-1",
                    "resourceVersion": "200"
                },
                "spec": { "app": "Sonarr" }
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        let result = update_status(
            &client,
            &app,
            StatusConditions {
                health: None,
                update: None,
                admin_creds: None,
                bazarr_sync: None,
                subgen_sync: None,
                prowlarr_sync: None,
                seerr_sync: None,
                maintainerr_sync: None,
                cleanuparr_sync: None,
                cleanuparr_bootstrap: None,
                cleanuparr_config: None,
                houndarr_sync: Vec::new(),
                houndarr_bootstrap: None,
                restore: None,
                download_data: None,
                peer_check: PeerCheck::Clear,
                rpc_auth: None,
                transmission_settings: None,
                queue_observed: None,
                download_loops: Vec::new(),
                health_warnings: None,
                config_storage: None,
            },
            None,
        )
        .await;
        assert!(
            result.is_ok(),
            "update_status should succeed, got: {result:?}"
        );
    }

    #[tokio::test]
    async fn update_status_not_ready_deployment() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let app = make_test_app("my-sonarr", "test", AppType::Sonarr);

        // GET deployment returns readyReplicas=0
        Mock::given(method("GET"))
            .and(path("/apis/apps/v1/namespaces/test/deployments/my-sonarr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "apps/v1",
                "kind": "Deployment",
                "metadata": {
                    "name": "my-sonarr",
                    "namespace": "test",
                    "uid": "deploy-uid-1",
                    "resourceVersion": "100"
                },
                "spec": {
                    "selector": { "matchLabels": { "app": "my-sonarr" } },
                    "template": {
                        "metadata": { "labels": { "app": "my-sonarr" } },
                        "spec": { "containers": [{ "name": "sonarr", "image": "sonarr:latest" }] }
                    }
                },
                "status": {
                    "readyReplicas": 0,
                    "replicas": 1,
                    "availableReplicas": 0
                }
            })))
            .mount(&mock_server)
            .await;

        // Capture and inspect the PATCH status call
        let status_mock = Mock::given(method("PATCH"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps/my-sonarr/status",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrApp",
                "metadata": {
                    "name": "my-sonarr",
                    "namespace": "test",
                    "uid": "sa-uid-1",
                    "resourceVersion": "200"
                },
                "spec": { "app": "Sonarr" }
            })))
            .expect(1)
            .mount_as_scoped(&mock_server)
            .await;

        let result = update_status(
            &client,
            &app,
            StatusConditions {
                health: None,
                update: None,
                admin_creds: None,
                bazarr_sync: None,
                subgen_sync: None,
                prowlarr_sync: None,
                seerr_sync: None,
                maintainerr_sync: None,
                cleanuparr_sync: None,
                cleanuparr_bootstrap: None,
                cleanuparr_config: None,
                houndarr_sync: Vec::new(),
                houndarr_bootstrap: None,
                restore: None,
                download_data: None,
                peer_check: PeerCheck::Clear,
                rpc_auth: None,
                transmission_settings: None,
                queue_observed: None,
                download_loops: Vec::new(),
                health_warnings: None,
                config_storage: None,
            },
            None,
        )
        .await;
        assert!(
            result.is_ok(),
            "update_status should succeed, got: {result:?}"
        );

        // Verify the PATCH was called (expect(1) will assert on drop)
        drop(status_mock);
    }

    const SONARR_RADARR: &[(AppType, &str)] =
        &[(AppType::Sonarr, "sonarr"), (AppType::Radarr, "radarr")];

    // ---- discover_namespace_apps tests ----

    #[tokio::test]
    async fn discover_apps_finds_sonarr_radarr() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        // List ServarrApps returns Sonarr + Radarr with api_key_secret
        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": {},
                "items": [
                    {
                        "apiVersion": "servarr.dev/v1alpha1",
                        "kind": "ServarrApp",
                        "metadata": {
                            "name": "my-sonarr",
                            "namespace": "test",
                            "uid": "sonarr-uid",
                            "resourceVersion": "1"
                        },
                        "spec": {
                            "app": "Sonarr",
                            "apiKeySecret": "sonarr-secret"
                        }
                    },
                    {
                        "apiVersion": "servarr.dev/v1alpha1",
                        "kind": "ServarrApp",
                        "metadata": {
                            "name": "my-radarr",
                            "namespace": "test",
                            "uid": "radarr-uid",
                            "resourceVersion": "1"
                        },
                        "spec": {
                            "app": "Radarr",
                            "apiKeySecret": "radarr-secret"
                        }
                    }
                ]
            })))
            .mount(&mock_server)
            .await;

        mount_secret_mock(
            &mock_server,
            "test",
            "sonarr-secret",
            json!({ "api-key": "c29uYXJyLWtleQ==" }),
        )
        .await;
        mount_secret_mock(
            &mock_server,
            "test",
            "radarr-secret",
            json!({ "api-key": "cmFkYXJyLWtleQ==" }),
        )
        .await;

        let result = discover_apps(&client, "test").await.map(|d| d.apps);
        assert!(
            result.is_ok(),
            "discover_namespace_apps should succeed, got: {result:?}"
        );
        let apps = result.unwrap();
        assert_eq!(apps.len(), 2, "should discover 2 apps");

        let sonarr = apps.iter().find(|a| a.name == "my-sonarr").unwrap();
        assert!(matches!(sonarr.app_type, AppType::Sonarr));
        assert_eq!(sonarr.api_key, "sonarr-key");

        let radarr = apps.iter().find(|a| a.name == "my-radarr").unwrap();
        assert!(matches!(radarr.app_type, AppType::Radarr));
        assert_eq!(radarr.api_key, "radarr-key");
    }

    #[tokio::test]
    async fn discover_apps_skips_transmission() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        // List ServarrApps returns Sonarr + Transmission
        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": {},
                "items": [
                    {
                        "apiVersion": "servarr.dev/v1alpha1",
                        "kind": "ServarrApp",
                        "metadata": {
                            "name": "my-sonarr",
                            "namespace": "test",
                            "uid": "sonarr-uid",
                            "resourceVersion": "1"
                        },
                        "spec": {
                            "app": "Sonarr",
                            "apiKeySecret": "sonarr-secret"
                        }
                    },
                    {
                        "apiVersion": "servarr.dev/v1alpha1",
                        "kind": "ServarrApp",
                        "metadata": {
                            "name": "my-transmission",
                            "namespace": "test",
                            "uid": "tx-uid",
                            "resourceVersion": "1"
                        },
                        "spec": {
                            "app": "Transmission",
                            "apiKeySecret": "tx-secret"
                        }
                    }
                ]
            })))
            .mount(&mock_server)
            .await;

        mount_secret_mock(
            &mock_server,
            "test",
            "sonarr-secret",
            json!({ "api-key": "c29uYXJyLWtleQ==" }),
        )
        .await;

        let result = discover_apps(&client, "test").await.map(|d| d.apps);
        assert!(
            result.is_ok(),
            "discover_namespace_apps should succeed, got: {result:?}"
        );
        let apps = result.unwrap();
        assert_eq!(
            apps.len(),
            1,
            "should discover only 1 app (Transmission excluded)"
        );
        assert_eq!(apps[0].name, "my-sonarr");
        assert!(
            !apps.iter().any(|a| a.name == "my-transmission"),
            "Transmission should not be in discovered results"
        );
    }

    /// A sync-eligible app with no `apiKeySecret` is reported as keyless, so a
    /// sync that auto-removes stale registrations can keep them instead of
    /// deleting the registration of an app it cannot sync.
    #[tokio::test]
    async fn discover_apps_reports_a_keyless_app() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": {},
                "items": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "metadata": {
                        "name": "my-sonarr",
                        "namespace": "test",
                        "uid": "sonarr-uid",
                        "resourceVersion": "1"
                    },
                    "spec": { "app": "Sonarr" }
                }]
            })))
            .mount(&mock_server)
            .await;

        let discovery = discover_apps(&client, "test").await.unwrap();
        assert!(discovery.apps.is_empty());
        assert!(discovery.unreadable.is_empty());
        assert_eq!(discovery.keyless.len(), 1);
        assert_eq!(
            discovery.keyless[0],
            (AppType::Sonarr, "my-sonarr".to_string())
        );
    }

    // ---- check_api_health tests ----

    #[tokio::test]
    async fn check_api_health_no_spec_returns_none() {
        // api_health_check not set → early return (None, None), no HTTP calls needed
        let mock_server = wiremock::MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        let (h, u) = check_api_health(&client, &app, None, None, None).await;
        assert!(h.is_none());
        assert!(u.is_none());
    }

    #[tokio::test]
    async fn check_api_health_enabled_no_api_key_returns_none() {
        use servarr_crds::ApiHealthCheckSpec;
        let mock_server = wiremock::MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.api_health_check = Some(ApiHealthCheckSpec {
            enabled: true,
            interval_seconds: None,
            auto_remove_orphaned_torrents: false,
        });
        // api_key_secret still None → early return (None, None)
        let (h, u) = check_api_health(&client, &app, None, None, None).await;
        assert!(h.is_none());
        assert!(u.is_none());
    }

    #[tokio::test]
    async fn check_api_health_sonarr_healthy() {
        use servarr_crds::ApiHealthCheckSpec;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.api_health_check = Some(ApiHealthCheckSpec {
            enabled: true,
            interval_seconds: None,
            auto_remove_orphaned_torrents: false,
        });
        app.spec.api_key_secret = Some("sonarr-apikey".to_string());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-apikey"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": { "name": "sonarr-apikey", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v3/system/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "version": "4.0.0" })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v3/update"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&mock_server)
            .await;

        let mock_uri = mock_server.uri();
        let (h, u) = check_api_health(&client, &app, Some(&mock_uri), None, None).await;

        let h = h.expect("health condition must be set");
        assert_eq!(h.status, "True", "should be healthy");
        assert_eq!(h.reason, "Healthy");

        let u = u.expect("update condition must be set");
        assert_eq!(u.reason, "UpToDate");
    }

    #[tokio::test]
    async fn check_api_health_sanitizes_response_body() {
        use servarr_crds::ApiHealthCheckSpec;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.api_health_check = Some(ApiHealthCheckSpec {
            enabled: true,
            interval_seconds: None,
            auto_remove_orphaned_torrents: false,
        });
        app.spec.api_key_secret = Some("sonarr-apikey".to_string());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-apikey"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": { "name": "sonarr-apikey", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v3/system/status"))
            .respond_with(
                ResponseTemplate::new(500).set_body_string("stack trace: /etc/sonarr/secrets.db"),
            )
            .mount(&mock_server)
            .await;

        let mock_uri = mock_server.uri();
        let (h, _u) = check_api_health(&client, &app, Some(&mock_uri), None, None).await;

        let h = h.expect("health condition must be set");
        assert_eq!(h.reason, "ApiError");
        assert!(
            !h.message.contains("/etc/sonarr/secrets.db"),
            "raw response body must not leak into the condition message, got: {}",
            h.message
        );
        // Sonarr's is_healthy() goes through the generated SDK client. #406 made
        // map_sdk_err preserve the real upstream status instead of flattening to
        // 0 — the mock returns 500, so that's what should show up here.
        assert!(
            h.message.contains("HTTP API error (status: 500)"),
            "expected log_summary()'s sanitized form in: {}",
            h.message
        );
    }

    // ---- #525: shared ServarrAccess dedup ----

    #[tokio::test]
    async fn check_api_health_uses_shared_servarr_access() {
        use servarr_crds::ApiHealthCheckSpec;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.api_health_check = Some(ApiHealthCheckSpec {
            enabled: true,
            interval_seconds: None,
            auto_remove_orphaned_torrents: false,
        });
        app.spec.api_key_secret = Some("sonarr-apikey".to_string());

        // The Secret GET must happen exactly once — resolve_servarr_access reads it,
        // and check_api_health reuses the result. If the consumer re-read the Secret,
        // this `.expect(1)` would fail when the mock server is checked on drop (#525).
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-apikey"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": { "name": "sonarr-apikey", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .up_to_n_times(1)
            .expect(1)
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v3/system/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "version": "4.0.0" })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v3/update"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&mock_server)
            .await;

        // Resolve the access once, as reconcile does.
        let access = resolve_servarr_access(&client, &app, "test").await;
        assert_eq!(access.api_key(), Some("sonarr-key"));

        // Pass the shared access to check_api_health. It must use the resolved key
        // without a second Secret GET.
        let mock_uri = mock_server.uri();
        let (h, u) = check_api_health(&client, &app, Some(&mock_uri), None, Some(&access)).await;

        let h = h.expect("health condition must be set");
        assert_eq!(h.status, "True", "should be healthy");
        assert_eq!(h.reason, "Healthy");

        let u = u.expect("update condition must be set");
        assert_eq!(u.reason, "UpToDate");
    }

    // ---- sync_admin_credentials tests ----

    #[tokio::test]
    async fn sync_admin_credentials_no_credentials_returns_none() {
        // admin_credentials not set → early return None, no HTTP calls needed
        let mock_server = wiremock::MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        let result = sync_admin_credentials(&client, &app, None, None, None).await;
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn sync_admin_credentials_sonarr_happy_path() {
        use servarr_crds::AdminCredentialsSpec;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.admin_credentials = Some(AdminCredentialsSpec {
            secret_name: "admin-creds".to_string(),
        });
        // No api_key_secret → api_key = "" (Sonarr path allows this)

        // K8s: GET admin-creds secret (username + password, base64-encoded)
        // "admin" → YWRtaW4=  |  "hunter2" → aHVudGVyMg==
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/admin-creds"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": { "name": "admin-creds", "namespace": "test" },
                "data": { "username": "YWRtaW4=", "password": "aHVudGVyMg==" }
            })))
            .mount(&mock_server)
            .await;

        // App: GET /api/v3/config/host → returns id=1
        Mock::given(method("GET"))
            .and(path("/api/v3/config/host"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": 1 })))
            .mount(&mock_server)
            .await;

        // App: PUT /api/v3/config/host/1 → success
        Mock::given(method("PUT"))
            .and(path("/api/v3/config/host/1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": 1 })))
            .mount(&mock_server)
            .await;

        let mock_uri = mock_server.uri();
        let result = sync_admin_credentials(&client, &app, Some(&mock_uri), None, None).await;

        let cond = result.expect("should return a condition");
        assert_eq!(
            cond.status, "True",
            "credentials should be configured successfully"
        );
        assert_eq!(cond.reason, "Configured");
    }

    #[tokio::test]
    async fn check_api_health_sonarr_unhealthy_empty_version() {
        use servarr_crds::ApiHealthCheckSpec;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.api_health_check = Some(ApiHealthCheckSpec {
            enabled: true,
            interval_seconds: None,
            auto_remove_orphaned_torrents: false,
        });
        app.spec.api_key_secret = Some("sonarr-apikey".to_string());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-apikey"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": { "name": "sonarr-apikey", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        // Empty version → is_healthy() returns false
        Mock::given(method("GET"))
            .and(path("/api/v3/system/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "version": "" })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v3/update"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&mock_server)
            .await;

        let mock_uri = mock_server.uri();
        let (h, _u) = check_api_health(&client, &app, Some(&mock_uri), None, None).await;

        let h = h.expect("health condition must be set");
        assert_eq!(h.status, "False", "empty version should be unhealthy");
        assert_eq!(h.reason, "Unhealthy");
    }

    #[tokio::test]
    async fn check_api_health_update_available() {
        use servarr_crds::ApiHealthCheckSpec;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.api_health_check = Some(ApiHealthCheckSpec {
            enabled: true,
            interval_seconds: None,
            auto_remove_orphaned_torrents: false,
        });
        app.spec.api_key_secret = Some("sonarr-apikey".to_string());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-apikey"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": { "name": "sonarr-apikey", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v3/system/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "version": "4.0.0" })))
            .mount(&mock_server)
            .await;

        // One installable update available
        Mock::given(method("GET"))
            .and(path("/api/v3/update"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
                "version": "4.1.0",
                "installed": false,
                "installable": true
            }])))
            .mount(&mock_server)
            .await;

        let mock_uri = mock_server.uri();
        let (_h, u) = check_api_health(&client, &app, Some(&mock_uri), None, None).await;

        let u = u.expect("update condition must be set");
        assert_eq!(u.status, "True");
        assert_eq!(u.reason, "UpdateAvailable");
    }

    // ---- sync_prowlarr_apps tests ----

    #[tokio::test]
    async fn sync_prowlarr_apps_empty_namespace_returns_ok() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut prowlarr = make_test_app("my-prowlarr", "test", AppType::Prowlarr);
        prowlarr.spec.api_key_secret = Some("prowlarr-key".to_string());

        // Prowlarr API key secret — "sonarr-key" reused as a valid UTF-8 value
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/prowlarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "prowlarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        // Discover apps in target namespace → empty list
        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": []
            })))
            .mount(&mock_server)
            .await;

        // Prowlarr list applications → nothing registered
        Mock::given(method("GET"))
            .and(path("/api/v1/applications"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&mock_server)
            .await;

        let recorder = make_recorder(&client);
        let obj_ref = prowlarr.object_ref(&());
        let mock_uri = mock_server.uri();
        let result = sync_prowlarr_apps(
            &client,
            &prowlarr,
            "test",
            &recorder,
            &obj_ref,
            Some(&mock_uri),
        )
        .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn sync_prowlarr_apps_adds_discovered_sonarr() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut prowlarr = make_test_app("my-prowlarr", "test", AppType::Prowlarr);
        prowlarr.spec.api_key_secret = Some("prowlarr-key".to_string());

        // Prowlarr API key secret
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/prowlarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "prowlarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        // Discover apps: one Sonarr with an API key secret
        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "metadata": {
                        "name": "my-sonarr",
                        "namespace": "test",
                        "uid": "sonarr-uid",
                        "resourceVersion": "1"
                    },
                    "spec": { "app": "Sonarr", "apiKeySecret": "sonarr-key" }
                }]
            })))
            .mount(&mock_server)
            .await;

        // discover_namespace_apps reads the Sonarr API key
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        // Prowlarr has no existing applications
        Mock::given(method("GET"))
            .and(path("/api/v1/applications"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&mock_server)
            .await;

        // Prowlarr should add the new Sonarr app
        Mock::given(method("POST"))
            .and(path("/api/v1/applications"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "id": 1,
                "name": "my-sonarr",
                "syncLevel": "fullSync",
                "implementation": "Sonarr",
                "configContract": "SonarrSettings",
                "fields": [],
                "tags": []
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        let recorder = make_recorder(&client);
        let obj_ref = prowlarr.object_ref(&());
        let mock_uri = mock_server.uri();
        let result = sync_prowlarr_apps(
            &client,
            &prowlarr,
            "test",
            &recorder,
            &obj_ref,
            Some(&mock_uri),
        )
        .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn sync_prowlarr_apps_removes_stale_app() {
        use wiremock::matchers::{method, path, path_regex};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut prowlarr = make_test_app("my-prowlarr", "test", AppType::Prowlarr);
        prowlarr.spec.api_key_secret = Some("prowlarr-key".to_string());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/prowlarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "prowlarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        // No apps discovered in namespace
        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": []
            })))
            .mount(&mock_server)
            .await;

        // Prowlarr has a stale app registered
        Mock::given(method("GET"))
            .and(path("/api/v1/applications"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
                "id": 5,
                "name": "old-sonarr",
                "syncLevel": "fullSync",
                "implementation": "Sonarr",
                "configContract": "SonarrSettings",
                "fields": [{ "name": "baseUrl", "value": "http://old-sonarr.test.svc:8989" }],
                "tags": []
            }])))
            .mount(&mock_server)
            .await;

        // Should delete the stale app
        Mock::given(method("DELETE"))
            .and(path_regex("/api/v1/applications/.*"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&mock_server)
            .await;

        let recorder = make_recorder(&client);
        let obj_ref = prowlarr.object_ref(&());
        let mock_uri = mock_server.uri();
        let result = sync_prowlarr_apps(
            &client,
            &prowlarr,
            "test",
            &recorder,
            &obj_ref,
            Some(&mock_uri),
        )
        .await;
        assert!(result.is_ok());
    }

    /// A keyless Sonarr cannot be synced, so it must not look like a vanished
    /// app. The stale registration stays, and the sync reports the failure.
    #[tokio::test]
    async fn sync_prowlarr_apps_keeps_registrations_when_an_app_is_keyless() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut prowlarr = make_test_app("my-prowlarr", "test", AppType::Prowlarr);
        prowlarr.spec.api_key_secret = Some("prowlarr-key".to_string());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/prowlarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "prowlarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        // One Sonarr with no apiKeySecret: it is keyless, not vanished.
        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "metadata": {
                        "name": "my-sonarr",
                        "namespace": "test",
                        "uid": "sonarr-uid",
                        "resourceVersion": "1"
                    },
                    "spec": { "app": "Sonarr" }
                }]
            })))
            .mount(&mock_server)
            .await;

        // Prowlarr still holds the registration.
        Mock::given(method("GET"))
            .and(path("/api/v1/applications"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
                "id": 5,
                "name": "my-sonarr",
                "syncLevel": "fullSync",
                "implementation": "Sonarr",
                "configContract": "SonarrSettings",
                "fields": [{ "name": "baseUrl", "value": "http://my-sonarr.test.svc:8989" }],
                "tags": []
            }])))
            .mount(&mock_server)
            .await;

        // No DELETE must fire: the registration is kept.
        Mock::given(method("DELETE"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&mock_server)
            .await;

        let recorder = make_recorder(&client);
        let obj_ref = prowlarr.object_ref(&());
        let mock_uri = mock_server.uri();
        let result = sync_prowlarr_apps(
            &client,
            &prowlarr,
            "test",
            &recorder,
            &obj_ref,
            Some(&mock_uri),
        )
        .await;
        // The registration is kept, so the sync succeeds.
        assert!(result.is_ok());
    }

    /// A rotated API key must reach Prowlarr. The update path compares the
    /// registered key, not only the name, so a new key is PUT to the app.
    #[tokio::test]
    async fn sync_prowlarr_apps_updates_when_the_api_key_rotates() {
        use wiremock::matchers::{method, path, path_regex};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut prowlarr = make_test_app("my-prowlarr", "test", AppType::Prowlarr);
        prowlarr.spec.api_key_secret = Some("prowlarr-key".to_string());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/prowlarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "prowlarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        // One discovered Sonarr whose Secret holds the new key.
        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "metadata": {
                        "name": "my-sonarr",
                        "namespace": "test",
                        "uid": "sonarr-uid",
                        "resourceVersion": "1"
                    },
                    "spec": { "app": "Sonarr", "apiKeySecret": "sonarr-key" }
                }]
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "cm90YXRlZC1rZXk=" }
            })))
            .mount(&mock_server)
            .await;

        // Prowlarr still holds the old key for the same baseUrl.
        Mock::given(method("GET"))
            .and(path("/api/v1/applications"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
                "id": 7,
                "name": "my-sonarr",
                "syncLevel": "fullSync",
                "implementation": "Sonarr",
                "configContract": "SonarrSettings",
                "fields": [
                    { "name": "baseUrl", "value": "http://my-sonarr.test.svc:8989" },
                    { "name": "apiKey", "value": "old-key" }
                ],
                "tags": []
            }])))
            .mount(&mock_server)
            .await;

        // The rotated key must be PUT to the existing app.
        Mock::given(method("PUT"))
            .and(path_regex("/api/v1/applications/7"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": 7,
                "name": "my-sonarr",
                "syncLevel": "fullSync",
                "implementation": "Sonarr",
                "configContract": "SonarrSettings",
                "fields": [
                    { "name": "baseUrl", "value": "http://my-sonarr.test.svc:8989" },
                    { "name": "apiKey", "value": "rotated-key" }
                ],
                "tags": []
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        let recorder = make_recorder(&client);
        let obj_ref = prowlarr.object_ref(&());
        let mock_uri = mock_server.uri();
        let result = sync_prowlarr_apps(
            &client,
            &prowlarr,
            "test",
            &recorder,
            &obj_ref,
            Some(&mock_uri),
        )
        .await;
        assert!(result.is_ok());
    }

    /// A failed add must be reported, not swallowed. The sync returns the
    /// failure message so the tenant sees which app failed.
    #[tokio::test]
    async fn sync_prowlarr_apps_reports_an_add_failure() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut prowlarr = make_test_app("my-prowlarr", "test", AppType::Prowlarr);
        prowlarr.spec.api_key_secret = Some("prowlarr-key".to_string());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/prowlarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "prowlarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "metadata": {
                        "name": "my-sonarr",
                        "namespace": "test",
                        "uid": "sonarr-uid",
                        "resourceVersion": "1"
                    },
                    "spec": { "app": "Sonarr", "apiKeySecret": "sonarr-key" }
                }]
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/applications"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&mock_server)
            .await;

        // Prowlarr rejects the new application.
        Mock::given(method("POST"))
            .and(path("/api/v1/applications"))
            .respond_with(ResponseTemplate::new(500))
            .expect(1)
            .mount(&mock_server)
            .await;

        let recorder = make_recorder(&client);
        let obj_ref = prowlarr.object_ref(&());
        let mock_uri = mock_server.uri();
        let result = sync_prowlarr_apps(
            &client,
            &prowlarr,
            "test",
            &recorder,
            &obj_ref,
            Some(&mock_uri),
        )
        .await;
        let message = result
            .expect_err("the sync must report the add failure")
            .to_string();
        assert!(message.contains("my-sonarr"), "{message}");
    }

    /// Radarr and Lidarr take the same add path as Sonarr, with their own
    /// implementation and config contract names.
    #[tokio::test]
    async fn sync_prowlarr_apps_adds_radarr_and_lidarr() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut prowlarr = make_test_app("my-prowlarr", "test", AppType::Prowlarr);
        prowlarr.spec.api_key_secret = Some("prowlarr-key".to_string());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/prowlarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "prowlarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": [
                    {
                        "apiVersion": "servarr.dev/v1alpha1",
                        "kind": "ServarrApp",
                        "metadata": {
                            "name": "my-radarr",
                            "namespace": "test",
                            "uid": "radarr-uid",
                            "resourceVersion": "1"
                        },
                        "spec": { "app": "Radarr", "apiKeySecret": "radarr-key" }
                    },
                    {
                        "apiVersion": "servarr.dev/v1alpha1",
                        "kind": "ServarrApp",
                        "metadata": {
                            "name": "my-lidarr",
                            "namespace": "test",
                            "uid": "lidarr-uid",
                            "resourceVersion": "1"
                        },
                        "spec": { "app": "Lidarr", "apiKeySecret": "lidarr-key" }
                    }
                ]
            })))
            .mount(&mock_server)
            .await;

        for name in ["radarr-key", "lidarr-key"] {
            Mock::given(method("GET"))
                .and(path(format!("/api/v1/namespaces/test/secrets/{name}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "apiVersion": "v1", "kind": "Secret",
                    "metadata": { "name": name, "namespace": "test" },
                    "data": { "api-key": "c29uYXJyLWtleQ==" }
                })))
                .mount(&mock_server)
                .await;
        }

        Mock::given(method("GET"))
            .and(path("/api/v1/applications"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&mock_server)
            .await;

        Mock::given(method("POST"))
            .and(path("/api/v1/applications"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "id": 1,
                "name": "my-radarr",
                "syncLevel": "fullSync",
                "implementation": "Radarr",
                "configContract": "RadarrSettings",
                "fields": [],
                "tags": []
            })))
            .expect(2)
            .mount(&mock_server)
            .await;

        let recorder = make_recorder(&client);
        let obj_ref = prowlarr.object_ref(&());
        let mock_uri = mock_server.uri();
        let result = sync_prowlarr_apps(
            &client,
            &prowlarr,
            "test",
            &recorder,
            &obj_ref,
            Some(&mock_uri),
        )
        .await;
        assert!(result.is_ok());
    }

    /// A stale registration with no id has no delete endpoint. The sync must
    /// report it instead of deleting id 0 or dropping it silently.
    #[tokio::test]
    async fn sync_prowlarr_apps_reports_a_stale_app_without_an_id() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut prowlarr = make_test_app("my-prowlarr", "test", AppType::Prowlarr);
        prowlarr.spec.api_key_secret = Some("prowlarr-key".to_string());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/prowlarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "prowlarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        // No apps discovered in the namespace.
        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": []
            })))
            .mount(&mock_server)
            .await;

        // Prowlarr holds a stale registration that carries no id.
        Mock::given(method("GET"))
            .and(path("/api/v1/applications"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
                "name": "old-sonarr",
                "syncLevel": "fullSync",
                "implementation": "Sonarr",
                "configContract": "SonarrSettings",
                "fields": [{ "name": "baseUrl", "value": "http://old-sonarr.test.svc:8989" }],
                "tags": []
            }])))
            .mount(&mock_server)
            .await;

        // No DELETE may fire: there is no id to delete.
        Mock::given(method("DELETE"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&mock_server)
            .await;

        let recorder = make_recorder(&client);
        let obj_ref = prowlarr.object_ref(&());
        let mock_uri = mock_server.uri();
        let result = sync_prowlarr_apps(
            &client,
            &prowlarr,
            "test",
            &recorder,
            &obj_ref,
            Some(&mock_uri),
        )
        .await;
        let message = result
            .expect_err("the sync must report the id-less stale app")
            .to_string();
        assert!(message.contains("old-sonarr"), "{message}");
    }

    // ---- sync_bazarr_apps tests ----

    #[tokio::test]
    async fn sync_bazarr_apps_empty_namespace_disables_both() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let bazarr = make_test_app("my-bazarr", "test", AppType::Bazarr);

        // child_name(bazarr, "api-key") = "my-bazarr-api-key"
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/my-bazarr-api-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "my-bazarr-api-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": []
            })))
            .mount(&mock_server)
            .await;

        // auto_remove=true (default): no Sonarr/Radarr → disable_sonarr + disable_radarr
        Mock::given(method("POST"))
            .and(path("/api/system/settings"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(2)
            .mount(&mock_server)
            .await;

        let mock_uri = mock_server.uri();
        let result = sync_bazarr_apps(&client, &bazarr, "test", Some(&mock_uri)).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn sync_bazarr_apps_configures_discovered_sonarr() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let bazarr = make_test_app("my-bazarr", "test", AppType::Bazarr);

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/my-bazarr-api-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "my-bazarr-api-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "metadata": {
                        "name": "my-sonarr", "namespace": "test",
                        "uid": "sonarr-uid", "resourceVersion": "1"
                    },
                    "spec": { "app": "Sonarr", "apiKeySecret": "sonarr-key" }
                }]
            })))
            .mount(&mock_server)
            .await;

        // discover_namespace_apps reads Sonarr's api key
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        // configure_sonarr POST + disable_radarr POST (auto_remove=true, no Radarr found)
        Mock::given(method("POST"))
            .and(path("/api/system/settings"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(2)
            .mount(&mock_server)
            .await;

        let mock_uri = mock_server.uri();
        let result = sync_bazarr_apps(&client, &bazarr, "test", Some(&mock_uri)).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn sync_bazarr_apps_sanitizes_configure_sonarr_response_body() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let bazarr = make_test_app("my-bazarr", "test", AppType::Bazarr);

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/my-bazarr-api-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "my-bazarr-api-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "metadata": {
                        "name": "my-sonarr", "namespace": "test",
                        "uid": "sonarr-uid", "resourceVersion": "1"
                    },
                    "spec": { "app": "Sonarr", "apiKeySecret": "sonarr-key" }
                }]
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        // Discovered Sonarr's API key is submitted in this request body — an
        // error response echoing it back must not reach the Bazarr sync
        // error (#398 follow-up: cross-object secret disclosure).
        Mock::given(method("POST"))
            .and(path("/api/system/settings"))
            .respond_with(
                ResponseTemplate::new(500).set_body_string("rejected: c29uYXJyLWtleQ== invalid"),
            )
            .mount(&mock_server)
            .await;

        let mock_uri = mock_server.uri();
        let err = sync_bazarr_apps(&client, &bazarr, "test", Some(&mock_uri))
            .await
            .expect_err("configure_sonarr failure must propagate as an error");
        let msg = err.to_string();
        assert!(
            !msg.contains("c29uYXJyLWtleQ=="),
            "the discovered app's API key must not leak into the sync error, got: {msg}"
        );
        assert!(
            msg.contains("HTTP API error (status: 500)"),
            "expected log_summary()'s sanitized form in: {msg}"
        );
    }

    // ---- sync_cross_app tests (#776) ----

    fn discovered_sonarr(name: &str, host: &str, port: i32, api_key: &str) -> DiscoveredApp {
        DiscoveredApp {
            name: name.to_string(),
            uid: format!("uid-{name}"),
            app_type: AppType::Sonarr,
            host: host.to_string(),
            port,
            api_key: api_key.to_string(),
            instance: None,
        }
    }

    fn discovered_radarr(name: &str, host: &str, port: i32, api_key: &str) -> DiscoveredApp {
        DiscoveredApp {
            name: name.to_string(),
            uid: format!("uid-{name}"),
            app_type: AppType::Radarr,
            host: host.to_string(),
            port,
            api_key: api_key.to_string(),
            instance: None,
        }
    }

    #[tokio::test]
    async fn sync_cross_app_registers_discovered_absent_from_existing() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/configuration/sonarr"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"instances": []})),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/configuration/radarr"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"instances": []})),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/configuration/sonarr/instances"))
            .respond_with(ResponseTemplate::new(201))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/configuration/radarr/instances"))
            .respond_with(ResponseTemplate::new(201))
            .expect(1)
            .mount(&server)
            .await;

        let client = servarr_api::CleanuparrClient::new(&server.uri(), "test-key").unwrap();
        let discovered = vec![
            discovered_sonarr("Sonarr1", "sonarr.media.svc", 8989, "sonarr-key"),
            discovered_radarr("Radarr1", "radarr.media.svc", 7878, "radarr-key"),
        ];

        let counts =
            cross_app::sync_cross_app(&client, "cleanuparr", SONARR_RADARR, &discovered).await;

        assert_eq!(counts.registered.get("sonarr"), Some(&1));
        assert_eq!(counts.registered.get("radarr"), Some(&1));
        assert_eq!(counts.failures, 0);
    }

    #[tokio::test]
    async fn sync_cross_app_skips_already_registered() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/configuration/sonarr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "instances": [{"name": "Sonarr1"}]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/configuration/radarr"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"instances": []})),
            )
            .mount(&server)
            .await;
        // No POST mock for sonarr: it must not be called (already registered).

        let client = servarr_api::CleanuparrClient::new(&server.uri(), "test-key").unwrap();
        let discovered = vec![discovered_sonarr(
            "Sonarr1",
            "sonarr.media.svc",
            8989,
            "sonarr-key",
        )];

        let counts =
            cross_app::sync_cross_app(&client, "cleanuparr", SONARR_RADARR, &discovered).await;

        assert_eq!(counts.registered.get("sonarr"), None);
        assert_eq!(counts.failures, 0);
    }

    #[tokio::test]
    async fn sync_cross_app_list_failure_for_one_kind_does_not_abort_others() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/configuration/sonarr"))
            .respond_with(ResponseTemplate::new(500).set_body_string("Internal error"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/configuration/radarr"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"instances": []})),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/configuration/radarr/instances"))
            .respond_with(ResponseTemplate::new(201))
            .expect(1)
            .mount(&server)
            .await;
        // No POST mock for sonarr: a list failure must abort registration for
        // that kind only, to avoid duplicate registrations on a transient error.

        let client = servarr_api::CleanuparrClient::new(&server.uri(), "test-key").unwrap();
        let discovered = vec![
            discovered_sonarr("Sonarr1", "sonarr.media.svc", 8989, "sonarr-key"),
            discovered_radarr("Radarr1", "radarr.media.svc", 7878, "radarr-key"),
        ];

        let counts =
            cross_app::sync_cross_app(&client, "cleanuparr", SONARR_RADARR, &discovered).await;

        assert_eq!(counts.registered.get("sonarr"), None);
        assert_eq!(counts.registered.get("radarr"), Some(&1));
        assert_eq!(counts.failures, 1);
    }

    #[tokio::test]
    async fn sync_cross_app_register_failure_counts_but_does_not_abort() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/configuration/sonarr"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"instances": []})),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/configuration/radarr"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"instances": []})),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/configuration/sonarr/instances"))
            .respond_with(ResponseTemplate::new(500).set_body_string("Internal error"))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/configuration/radarr/instances"))
            .respond_with(ResponseTemplate::new(201))
            .expect(1)
            .mount(&server)
            .await;

        let client = servarr_api::CleanuparrClient::new(&server.uri(), "test-key").unwrap();
        let discovered = vec![
            discovered_sonarr("Sonarr1", "sonarr.media.svc", 8989, "sonarr-key"),
            discovered_radarr("Radarr1", "radarr.media.svc", 7878, "radarr-key"),
        ];

        let counts =
            cross_app::sync_cross_app(&client, "cleanuparr", SONARR_RADARR, &discovered).await;

        assert_eq!(counts.registered.get("sonarr"), None);
        assert_eq!(counts.registered.get("radarr"), Some(&1));
        assert_eq!(counts.failures, 1);
    }

    // ---- sync_maintainerr_servers tests ----

    #[tokio::test]
    async fn sync_maintainerr_servers_empty_namespace_returns_ok() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let maintainerr = make_test_app("my-maintainerr", "test", AppType::Maintainerr);

        // child_name(maintainerr, "api-key") = "my-maintainerr-api-key"
        Mock::given(method("GET"))
            .and(path(
                "/api/v1/namespaces/test/secrets/my-maintainerr-api-key",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "my-maintainerr-api-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": []
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/settings/sonarr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/settings/radarr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&mock_server)
            .await;

        let mock_uri = mock_server.uri();
        let result = sync_maintainerr_servers(&client, &maintainerr, "test", Some(&mock_uri)).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn sync_maintainerr_servers_sanitizes_list_sonarr_response_body() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let maintainerr = make_test_app("my-maintainerr", "test", AppType::Maintainerr);

        Mock::given(method("GET"))
            .and(path(
                "/api/v1/namespaces/test/secrets/my-maintainerr-api-key",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "my-maintainerr-api-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": []
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/settings/sonarr"))
            .respond_with(
                ResponseTemplate::new(500).set_body_string("stack trace: /etc/maintainerr/db"),
            )
            .mount(&mock_server)
            .await;

        let mock_uri = mock_server.uri();
        let err = sync_maintainerr_servers(&client, &maintainerr, "test", Some(&mock_uri))
            .await
            .expect_err("list_sonarr failure must abort the sync");
        let msg = err.to_string();
        assert!(
            !msg.contains("/etc/maintainerr/db"),
            "raw response body must not leak into the sync error, got: {msg}"
        );
        assert!(
            msg.contains("HTTP API error (status: 500)"),
            "expected log_summary()'s sanitized form in: {msg}"
        );
    }

    // ---- sync_maintainerr_servers Plex-wiring tests (#151, #251) ----
    //
    // These exercise sync_maintainerr_servers end to end: the ServarrApp list call
    // (shared by discover_namespace_apps and the separate Plex lookup), the
    // plex-token secret read, and the two Maintainerr calls (set_plex_token then
    // set_plex) that configure Plex. Secret data values are base64-encoded as
    // required by the kube Secret.data format:
    //   "my-plex-token" → "bXktcGxleC10b2tlbg=="

    async fn mount_servarrapps_list(mock_server: &MockServer, items: serde_json::Value) {
        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": {},
                "items": items
            })))
            .mount(mock_server)
            .await;
    }

    fn plex_app_json(name: &str) -> serde_json::Value {
        json!({
            "apiVersion": "servarr.dev/v1alpha1",
            "kind": "ServarrApp",
            "metadata": {
                "name": name,
                "namespace": "test",
                "uid": "plex-uid",
                "resourceVersion": "1"
            },
            "spec": { "app": "Plex" }
        })
    }

    async fn mount_maintainerr_list_mocks(m_server: &MockServer) {
        Mock::given(method("GET"))
            .and(path("/api/settings/sonarr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(m_server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/settings/radarr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(m_server)
            .await;
    }

    fn maintainerr_app_with_plex_sync(plex_token_secret: Option<&str>) -> ServarrApp {
        let mut app = make_test_app("my-maintainerr", "test", AppType::Maintainerr);
        app.spec.maintainerr_sync = Some(servarr_crds::MaintainerrSyncSpec {
            enabled: true,
            namespace_scope: None,
            plex_token_secret: plex_token_secret.map(str::to_string),
        });
        app
    }

    async fn mount_maintainerr_api_key_secret(mock_server: &MockServer, maintainerr: &ServarrApp) {
        mount_secret_mock(
            mock_server,
            "test",
            &servarr_resources::common::child_name(maintainerr, "api-key"),
            json!({ "api-key": "bWFpbnRhaW5lcnIta2V5" }),
        )
        .await;
    }

    #[tokio::test]
    async fn sync_maintainerr_configures_plex_via_servarrapp_lookup() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let m_server = MockServer::start().await;

        let maintainerr = maintainerr_app_with_plex_sync(Some("plex-token-secret"));
        let port = servarr_crds::AppDefaults::try_for_app(&AppType::Plex)
            .expect("Plex defaults")
            .service
            .ports[0]
            .port as u16;

        mount_maintainerr_api_key_secret(&mock_server, &maintainerr).await;
        mount_secret_mock(
            &mock_server,
            "test",
            "plex-token-secret",
            json!({ "plex-token": "bXktcGxleC10b2tlbg==" }),
        )
        .await;
        mount_servarrapps_list(&mock_server, json!([plex_app_json("my-plex")])).await;
        mount_maintainerr_list_mocks(&m_server).await;

        Mock::given(method("POST"))
            .and(path("/api/settings/plex/token"))
            .and(body_json(json!({ "plex_auth_token": "my-plex-token" })))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&m_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/settings"))
            .and(body_json(json!({
                "plex_hostname": "my-plex.test.svc",
                "plex_port": port,
            })))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&m_server)
            .await;

        let result =
            sync_maintainerr_servers(&client, &maintainerr, "test", Some(&m_server.uri())).await;
        assert!(result.is_ok(), "expected Ok, got {result:?}");
    }

    #[tokio::test]
    async fn sync_maintainerr_no_plex_token_secret_skips_plex() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let m_server = MockServer::start().await;

        let maintainerr = maintainerr_app_with_plex_sync(None);
        mount_maintainerr_api_key_secret(&mock_server, &maintainerr).await;
        mount_servarrapps_list(&mock_server, json!([plex_app_json("my-plex")])).await;
        mount_maintainerr_list_mocks(&m_server).await;

        // No plex-token-secret mock mounted, and no Plex endpoints mounted on
        // m_server: reading the secret and calling Plex endpoints must never be
        // attempted when plex_token_secret is None.
        let result =
            sync_maintainerr_servers(&client, &maintainerr, "test", Some(&m_server.uri())).await;
        assert!(result.is_ok(), "expected Ok, got {result:?}");
    }

    #[tokio::test]
    async fn sync_maintainerr_missing_plex_token_key_skips_plex_without_failure() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let m_server = MockServer::start().await;

        let maintainerr = maintainerr_app_with_plex_sync(Some("plex-token-secret"));
        mount_maintainerr_api_key_secret(&mock_server, &maintainerr).await;
        // Secret exists but lacks the plex-token key.
        mount_secret_mock(&mock_server, "test", "plex-token-secret", json!({})).await;
        mount_servarrapps_list(&mock_server, json!([plex_app_json("my-plex")])).await;
        mount_maintainerr_list_mocks(&m_server).await;

        // A missing key is logged and treated as "Plex not configured", not a
        // sync failure — matches the read_secret_key contract used everywhere else.
        let result =
            sync_maintainerr_servers(&client, &maintainerr, "test", Some(&m_server.uri())).await;
        assert!(result.is_ok(), "expected Ok, got {result:?}");
    }

    #[tokio::test]
    async fn sync_maintainerr_names_an_app_whose_key_cannot_be_read() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let m_server = MockServer::start().await;

        let maintainerr = maintainerr_app_with_plex_sync(None);
        mount_maintainerr_api_key_secret(&mock_server, &maintainerr).await;
        // The secret of this Seerr app does not exist.
        let seerr = json!([{
            "apiVersion": "servarr.dev/v1alpha1",
            "kind": "ServarrApp",
            "metadata": { "name": "my-seerr", "namespace": "test" },
            "spec": { "app": "Seerr", "apiKeySecret": "gone", "serviceName": "requests" }
        }]);
        mount_servarrapps_list(&mock_server, seerr).await;
        mount_maintainerr_list_mocks(&m_server).await;

        let message =
            sync_maintainerr_servers(&client, &maintainerr, "test", Some(&m_server.uri()))
                .await
                .expect_err("an unreadable app is a failed sync")
                .to_string();

        assert!(
            message.contains("seerr my-seerr: cannot read the API key Secret"),
            "{message}"
        );
    }

    #[tokio::test]
    async fn sync_maintainerr_plex_token_secret_api_error_counts_as_failure() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let m_server = MockServer::start().await;

        let maintainerr = maintainerr_app_with_plex_sync(Some("plex-token-secret"));
        mount_maintainerr_api_key_secret(&mock_server, &maintainerr).await;
        // Secret read fails with a non-404 K8s API error (e.g. RBAC denial).
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/plex-token-secret"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "apiVersion": "v1",
                "kind": "Status",
                "metadata": {},
                "status": "Failure",
                "message": "secrets \"plex-token-secret\" is forbidden",
                "reason": "Forbidden",
                "code": 403
            })))
            .mount(&mock_server)
            .await;
        mount_servarrapps_list(&mock_server, json!([plex_app_json("my-plex")])).await;
        mount_maintainerr_list_mocks(&m_server).await;

        // A non-404 Kubernetes API error (permission denied, transient failure) is an
        // infrastructure problem, not an intentional skip — it must count as a sync
        // failure so the controller retries with backoff (#253).
        let result =
            sync_maintainerr_servers(&client, &maintainerr, "test", Some(&m_server.uri())).await;
        assert!(result.is_err(), "expected Err, got {result:?}");
    }

    #[tokio::test]
    async fn sync_maintainerr_no_plex_servarrapp_skips_plex() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let m_server = MockServer::start().await;

        let maintainerr = maintainerr_app_with_plex_sync(Some("plex-token-secret"));
        mount_maintainerr_api_key_secret(&mock_server, &maintainerr).await;
        mount_secret_mock(
            &mock_server,
            "test",
            "plex-token-secret",
            json!({ "plex-token": "bXktcGxleC10b2tlbg==" }),
        )
        .await;
        // No Plex ServarrApp in the namespace — token is present but there's
        // nothing to configure it against.
        mount_servarrapps_list(&mock_server, json!([])).await;
        mount_maintainerr_list_mocks(&m_server).await;

        let result =
            sync_maintainerr_servers(&client, &maintainerr, "test", Some(&m_server.uri())).await;
        assert!(result.is_ok(), "expected Ok, got {result:?}");
    }

    #[tokio::test]
    async fn sync_maintainerr_set_plex_token_failure_counts_as_sync_failure() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let m_server = MockServer::start().await;

        let maintainerr = maintainerr_app_with_plex_sync(Some("plex-token-secret"));
        mount_maintainerr_api_key_secret(&mock_server, &maintainerr).await;
        mount_secret_mock(
            &mock_server,
            "test",
            "plex-token-secret",
            json!({ "plex-token": "bXktcGxleC10b2tlbg==" }),
        )
        .await;
        mount_servarrapps_list(&mock_server, json!([plex_app_json("my-plex")])).await;
        mount_maintainerr_list_mocks(&m_server).await;

        Mock::given(method("POST"))
            .and(path("/api/settings/plex/token"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&m_server)
            .await;

        let result =
            sync_maintainerr_servers(&client, &maintainerr, "test", Some(&m_server.uri())).await;
        assert!(
            result.is_err(),
            "a failed Plex token call must surface as a sync failure"
        );
    }

    // ---- sync_subgen_jellyfin tests ----

    #[tokio::test]
    async fn sync_subgen_jellyfin_no_jellyfin_returns_err() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let subgen = make_test_app("my-subgen", "test", AppType::Subgen);

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": []
            })))
            .mount(&mock_server)
            .await;

        let mock_uri = mock_server.uri();
        let result = sync_subgen_jellyfin(&client, &subgen, "test", Some(&mock_uri)).await;
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("no Jellyfin CR found"),
            "expected Jellyfin error, got: {msg}"
        );
    }

    #[tokio::test]
    async fn sync_subgen_jellyfin_patches_deployment() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let subgen = make_test_app("my-subgen", "test", AppType::Subgen);

        // Jellyfin CR in target namespace
        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "metadata": {
                        "name": "my-jellyfin", "namespace": "test",
                        "uid": "jf-uid", "resourceVersion": "1"
                    },
                    "spec": { "app": "Jellyfin", "apiKeySecret": "jellyfin-key" }
                }]
            })))
            .mount(&mock_server)
            .await;

        // Jellyfin API key secret (read from target_ns)
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/jellyfin-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "jellyfin-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        // Subgen Deployment PATCH via SSA
        Mock::given(method("PATCH"))
            .and(path("/apis/apps/v1/namespaces/test/deployments/my-subgen"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "apps/v1", "kind": "Deployment",
                "metadata": { "name": "my-subgen", "namespace": "test" },
                "spec": {
                    "selector": { "matchLabels": { "app": "my-subgen" } },
                    "template": {
                        "metadata": { "labels": { "app": "my-subgen" } },
                        "spec": { "containers": [{ "name": "subgen", "image": "subgen:latest" }] }
                    }
                }
            })))
            .mount(&mock_server)
            .await;

        let mock_uri = mock_server.uri();
        let result = sync_subgen_jellyfin(&client, &subgen, "test", Some(&mock_uri)).await;
        assert!(result.is_ok());
    }

    // ---- sync_seerr_servers tests ----

    #[tokio::test]
    async fn sync_seerr_servers_no_api_key_secret_returns_err() {
        use wiremock::MockServer;

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);

        let seerr = make_test_app("my-seerr", "test", AppType::Seerr);
        // api_key_secret is None → must return Err immediately

        let obj_ref = seerr.object_ref(&());
        let mock_uri = mock_server.uri();
        let result = sync_seerr_servers(
            &client,
            &seerr,
            "test",
            &recorder,
            &obj_ref,
            Some(&mock_uri),
        )
        .await;
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("api_key_secret"),
            "expected api_key_secret error, got: {msg}"
        );
    }

    #[tokio::test]
    async fn sync_seerr_servers_empty_namespace_returns_ok() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);

        let mut seerr = make_test_app("my-seerr", "test", AppType::Seerr);
        seerr.spec.api_key_secret = Some("seerr-key".to_string());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/seerr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "seerr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": []
            })))
            .mount(&mock_server)
            .await;

        // Seerr API: list_sonarr + list_radarr at /settings/sonarr and /settings/radarr
        Mock::given(method("GET"))
            .and(path("/settings/sonarr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/settings/radarr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&mock_server)
            .await;

        let obj_ref = seerr.object_ref(&());
        let mock_uri = mock_server.uri();
        let result = sync_seerr_servers(
            &client,
            &seerr,
            "test",
            &recorder,
            &obj_ref,
            Some(&mock_uri),
        )
        .await;
        assert!(result.is_ok());
    }

    // ---- try_restore ----

    #[tokio::test]
    async fn try_restore_no_api_key_secret_returns_err() {
        let mock_server = wiremock::MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);

        let sonarr = make_test_app("my-sonarr", "test", AppType::Sonarr);
        // api_key_secret is None by default in make_test_app

        let obj_ref = sonarr.object_ref(&());
        let result = try_restore(&client, &sonarr, 42, &recorder, &obj_ref, None).await;
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("api_key_secret"),
            "expected api_key_secret error, got: {msg}"
        );
    }

    #[tokio::test]
    async fn try_restore_success() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);

        let mut sonarr = make_test_app("my-sonarr", "test", AppType::Sonarr);
        sonarr.spec.api_key_secret = Some("sonarr-key".to_string());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("POST"))
            .and(path("/api/v3/system/backup/restore/42"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&mock_server)
            .await;

        let obj_ref = sonarr.object_ref(&());
        let mock_uri = mock_server.uri();
        let result = try_restore(&client, &sonarr, 42, &recorder, &obj_ref, Some(&mock_uri)).await;
        assert!(result.is_ok());
    }

    // ---- cleanup_prowlarr_registration ----

    #[tokio::test]
    async fn cleanup_prowlarr_registration_no_prowlarr_returns_ok() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);

        let sonarr = make_test_app("my-sonarr", "test", AppType::Sonarr);

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": []
            })))
            .mount(&mock_server)
            .await;

        let obj_ref = sonarr.object_ref(&());
        let mock_uri = mock_server.uri();
        let result = cleanup_prowlarr_registration(
            &client,
            &sonarr,
            "test",
            &recorder,
            &obj_ref,
            Some(&mock_uri),
        )
        .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn cleanup_prowlarr_registration_deletes_registered_app() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);

        // The Sonarr app being deleted — its URL is http://my-sonarr.test.svc:8989
        let sonarr = make_test_app("my-sonarr", "test", AppType::Sonarr);

        // Prowlarr CR in the namespace with sync enabled
        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "metadata": { "name": "my-prowlarr", "namespace": "test",
                                  "uid": "prowl-uid", "resourceVersion": "1" },
                    "spec": {
                        "app": "Prowlarr",
                        "apiKeySecret": "my-prowlarr-api-key",
                        "prowlarrSync": { "enabled": true }
                    }
                }]
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/my-prowlarr-api-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "my-prowlarr-api-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        // Prowlarr has the Sonarr app registered
        Mock::given(method("GET"))
            .and(path("/api/v1/applications"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
                "id": 42,
                "name": "Sonarr",
                "syncLevel": "fullSync",
                "implementation": "Sonarr",
                "configContract": "SonarrSettings",
                "fields": [
                    { "name": "baseUrl", "value": "http://my-sonarr.test.svc:8989" },
                    { "name": "apiKey", "value": "sonarr-key" }
                ],
                "tags": []
            }])))
            .mount(&mock_server)
            .await;

        Mock::given(method("DELETE"))
            .and(path("/api/v1/applications/42"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&mock_server)
            .await;

        let obj_ref = sonarr.object_ref(&());
        let mock_uri = mock_server.uri();
        let result = cleanup_prowlarr_registration(
            &client,
            &sonarr,
            "test",
            &recorder,
            &obj_ref,
            Some(&mock_uri),
        )
        .await;
        assert!(result.is_ok());
    }

    /// A Prowlarr application with no id must fail Transient, never delete by id 0.
    /// A delete of id 0 that 404s would classify as Terminal and release the
    /// finalizer, leaving the real registration in Prowlarr.
    #[tokio::test]
    async fn cleanup_prowlarr_registration_without_id_is_transient() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);

        let sonarr = make_test_app("my-sonarr", "test", AppType::Sonarr);

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "metadata": { "name": "my-prowlarr", "namespace": "test",
                                  "uid": "prowl-uid", "resourceVersion": "1" },
                    "spec": {
                        "app": "Prowlarr",
                        "apiKeySecret": "my-prowlarr-api-key",
                        "prowlarrSync": { "enabled": true }
                    }
                }]
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/my-prowlarr-api-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "my-prowlarr-api-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        // Prowlarr has the Sonarr app registered, but with no id.
        Mock::given(method("GET"))
            .and(path("/api/v1/applications"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
                "name": "Sonarr",
                "syncLevel": "fullSync",
                "implementation": "Sonarr",
                "configContract": "SonarrSettings",
                "fields": [
                    { "name": "baseUrl", "value": "http://my-sonarr.test.svc:8989" },
                    { "name": "apiKey", "value": "sonarr-key" }
                ],
                "tags": []
            }])))
            .mount(&mock_server)
            .await;
        // No DELETE mock is mounted. If the code deletes by id 0, wiremock answers
        // 404, which classifies as Terminal, and the assertion below fails.

        let obj_ref = sonarr.object_ref(&());
        let mock_uri = mock_server.uri();
        let result = cleanup_prowlarr_registration(
            &client,
            &sonarr,
            "test",
            &recorder,
            &obj_ref,
            Some(&mock_uri),
        )
        .await;
        assert!(result.is_err());
    }

    // ---- cleanup_seerr_registration ----

    #[tokio::test]
    async fn cleanup_seerr_registration_no_seerr_returns_ok() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);

        let sonarr = make_test_app("my-sonarr", "test", AppType::Sonarr);

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": []
            })))
            .mount(&mock_server)
            .await;

        let obj_ref = sonarr.object_ref(&());
        let mock_uri = mock_server.uri();
        let result = cleanup_seerr_registration(
            &client,
            &sonarr,
            "test",
            &recorder,
            &obj_ref,
            Some(&mock_uri),
        )
        .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn cleanup_seerr_registration_sonarr_deletes_matching_server() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);

        // Sonarr app being deleted — hostname my-sonarr.test.svc, port 8989
        let sonarr = make_test_app("my-sonarr", "test", AppType::Sonarr);

        // Seerr CR in the namespace with sync enabled
        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "metadata": { "name": "my-seerr", "namespace": "test",
                                  "uid": "seerr-uid", "resourceVersion": "1" },
                    "spec": {
                        "app": "Seerr",
                        "apiKeySecret": "my-seerr-api-key",
                        "seerrSync": { "enabled": true }
                    }
                }]
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/my-seerr-api-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "my-seerr-api-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        // Seerr has the Sonarr server registered
        Mock::given(method("GET"))
            .and(path("/settings/sonarr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
                "id": 7,
                "name": "Sonarr Main",
                "hostname": "my-sonarr.test.svc",
                "port": 8989,
                "apiKey": "sonarr-key",
                "useSsl": false,
                "activeProfileId": 1,
                "activeProfileName": "Any",
                "activeDirectory": "/tv",
                "is4k": false,
                "enableSeasonFolders": true,
                "isDefault": false
            }])))
            .mount(&mock_server)
            .await;

        Mock::given(method("DELETE"))
            .and(path("/settings/sonarr/7"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": 7,
                "name": "Sonarr Main",
                "hostname": "my-sonarr.test.svc",
                "port": 8989,
                "apiKey": "sonarr-key",
                "useSsl": false,
                "activeProfileId": 1,
                "activeProfileName": "Any",
                "activeDirectory": "/tv",
                "is4k": false,
                "enableSeasonFolders": true,
                "isDefault": false
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        let obj_ref = sonarr.object_ref(&());
        let mock_uri = mock_server.uri();
        let result = cleanup_seerr_registration(
            &client,
            &sonarr,
            "test",
            &recorder,
            &obj_ref,
            Some(&mock_uri),
        )
        .await;
        assert!(result.is_ok());
    }

    // ---- maybe_run_backup tests ----

    #[tokio::test]
    async fn maybe_run_backup_no_backup_spec_returns_none() {
        let mock_server = wiremock::MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        let recorder = make_recorder(&client);
        let obj_ref = app.object_ref(&());

        let result = maybe_run_backup(&client, &app, &recorder, &obj_ref, None).await;
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn maybe_run_backup_disabled_returns_none() {
        use servarr_crds::BackupSpec;

        let mock_server = wiremock::MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.backup = Some(BackupSpec {
            enabled: false,
            schedule: "0 3 * * *".into(),
            ..Default::default()
        });
        let recorder = make_recorder(&client);
        let obj_ref = app.object_ref(&());

        let result = maybe_run_backup(&client, &app, &recorder, &obj_ref, None).await;
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn maybe_run_backup_no_api_key_secret_returns_none() {
        use servarr_crds::BackupSpec;

        let mock_server = wiremock::MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        // enabled but no api_key_secret → ? propagates None
        app.spec.backup = Some(BackupSpec {
            enabled: true,
            schedule: "0 3 * * *".into(),
            ..Default::default()
        });
        app.spec.api_key_secret = None;
        let recorder = make_recorder(&client);
        let obj_ref = app.object_ref(&());

        let result = maybe_run_backup(&client, &app, &recorder, &obj_ref, None).await;
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn maybe_run_backup_secret_read_error_returns_error_status() {
        use servarr_crds::BackupSpec;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.backup = Some(BackupSpec {
            enabled: true,
            schedule: "0 3 * * *".into(),
            ..Default::default()
        });
        app.spec.api_key_secret = Some("missing-secret".into());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/missing-secret"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({
                "kind": "Status", "apiVersion": "v1",
                "status": "Failure", "reason": "NotFound", "code": 404
            })))
            .mount(&mock_server)
            .await;

        let recorder = make_recorder(&client);
        let obj_ref = app.object_ref(&());

        let result = maybe_run_backup(&client, &app, &recorder, &obj_ref, None).await;
        let status = result.expect("should return Some(BackupStatus) on secret read error");
        let msg = status
            .last_backup_result
            .expect("should have error message");
        assert!(
            msg.contains("secret read error"),
            "expected 'secret read error' in: {msg}"
        );
    }

    #[tokio::test]
    async fn maybe_run_backup_not_due_returns_existing_status() {
        use servarr_crds::{BackupSpec, BackupStatus as CrdBackupStatus};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.backup = Some(BackupSpec {
            enabled: true,
            schedule: "0 3 * * *".into(),
            ..Default::default()
        });
        app.spec.api_key_secret = Some("sonarr-key".into());
        // last_backup_time far in the future → next scheduled after it is also in the future
        let existing_status = CrdBackupStatus {
            last_backup_time: Some("2099-01-01T00:00:00Z".into()),
            last_backup_result: Some("success".into()),
            backup_count: 2,
            pending_command_id: None,
        };
        app.status = Some(servarr_crds::ServarrAppStatus {
            backup_status: Some(existing_status.clone()),
            health_warning_count: None,
            ..Default::default()
        });

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        let recorder = make_recorder(&client);
        let obj_ref = app.object_ref(&());

        let result = maybe_run_backup(&client, &app, &recorder, &obj_ref, None).await;
        let returned = result.expect("should return Some when backup not due");
        assert_eq!(returned.last_backup_result.as_deref(), Some("success"));
        assert_eq!(returned.backup_count, 2);
    }

    async fn mount_backup_list_once(server: &wiremock::MockServer, backups: serde_json::Value) {
        use wiremock::matchers::{method, path};
        wiremock::Mock::given(method("GET"))
            .and(path("/api/v3/system/backup"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(backups))
            .up_to_n_times(1)
            .mount(server)
            .await;
    }

    /// The first list is empty, and the `Backup` command completes.
    async fn mount_backup_command(server: &wiremock::MockServer) {
        use wiremock::matchers::{method, path};
        mount_backup_list_once(server, serde_json::json!([])).await;
        wiremock::Mock::given(method("POST"))
            .and(path("/api/v3/command"))
            .respond_with(
                wiremock::ResponseTemplate::new(201).set_body_json(serde_json::json!({ "id": 9 })),
            )
            .mount(server)
            .await;
        wiremock::Mock::given(method("GET"))
            .and(path("/api/v3/command/9"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "id": 9, "status": "completed" })),
            )
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn maybe_run_backup_success_never_backed_up() {
        use servarr_crds::BackupSpec;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.backup = Some(BackupSpec {
            enabled: true,
            schedule: "0 3 * * *".into(),
            retention_count: 5,
        });
        app.spec.api_key_secret = Some("sonarr-key".into());
        // No status → never backed up → is_due = true

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        mount_backup_command(&mock_server).await;

        // GET /api/v3/system/backup → list (called twice: pruning + backup_count)
        // 1 backup ≤ retention of 5 → no pruning needed
        Mock::given(method("GET"))
            .and(path("/api/v3/system/backup"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {
                    "id": 1,
                    "name": "sonarr_backup.zip",
                    "path": "/config/Backups/sonarr_backup.zip",
                    "size": 1048576,
                    "time": "2026-06-25T03:00:00Z"
                }
            ])))
            .mount(&mock_server)
            .await;

        let recorder = make_recorder(&client);
        let obj_ref = app.object_ref(&());
        let mock_uri = mock_server.uri();

        let result = maybe_run_backup(&client, &app, &recorder, &obj_ref, Some(&mock_uri)).await;
        let status = result.expect("should return Some(BackupStatus) on success");
        assert_eq!(status.last_backup_result.as_deref(), Some("success"));
        assert!(status.last_backup_time.is_some());
        assert_eq!(status.backup_count, 1);
    }

    #[tokio::test]
    async fn maybe_run_backup_prunes_exactly_one_over_retention() {
        use servarr_crds::BackupSpec;
        use wiremock::matchers::{method, path, path_regex};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.backup = Some(BackupSpec {
            enabled: true,
            schedule: "0 3 * * *".into(),
            retention_count: 2,
        });
        app.spec.api_key_secret = Some("sonarr-key".into());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        mount_backup_command(&mock_server).await;

        // 3 backups > retention of 2 → exactly one must be pruned.
        Mock::given(method("GET"))
            .and(path("/api/v3/system/backup"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                { "id": 1, "name": "a.zip", "path": "/config/Backups/a.zip", "size": 1, "time": "2026-06-23T03:00:00Z" },
                { "id": 2, "name": "b.zip", "path": "/config/Backups/b.zip", "size": 1, "time": "2026-06-24T03:00:00Z" },
                { "id": 3, "name": "c.zip", "path": "/config/Backups/c.zip", "size": 1, "time": "2026-06-25T03:00:00Z" }
            ])))
            .mount(&mock_server)
            .await;

        Mock::given(method("DELETE"))
            .and(path_regex(r"/api/v3/system/backup/\d+"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&mock_server)
            .await;

        let recorder = make_recorder(&client);
        let obj_ref = app.object_ref(&());
        let mock_uri = mock_server.uri();

        let result = maybe_run_backup(&client, &app, &recorder, &obj_ref, Some(&mock_uri)).await;
        let status = result.expect("should return Some(BackupStatus) on success");
        assert_eq!(status.last_backup_result.as_deref(), Some("success"));
        assert_eq!(
            status.backup_count, 2,
            "backup_count must be clamped to retention"
        );
    }

    // A failed list_backups() during pruning must not be silently dropped: pruning is skipped
    // (nothing to sort/delete without a list), but the failure is now counted so old backups
    // silently accumulating past retention is visible in metrics, not just absent DELETE calls.
    #[tokio::test]
    async fn maybe_run_backup_list_failure_during_pruning_counts_the_failure() {
        use servarr_crds::BackupSpec;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.backup = Some(BackupSpec {
            enabled: true,
            schedule: "0 3 * * *".into(),
            retention_count: 2,
        });
        app.spec.api_key_secret = Some("sonarr-key".into());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        mount_backup_command(&mock_server).await;
        let made = json!([{ "id": 3, "name": "new.zip", "path": "/b/new.zip" }]);
        mount_backup_list_once(&mock_server, made).await;

        // No Mock mounted for GET /api/v3/system/backup, so list_backups() fails (wiremock
        // returns 404 for any unmatched request) — pruning must warn and count the failure,
        // never silently skip with no signal.
        let app_type = app.spec.app.as_str();
        let before = crate::metrics::BACKUP_OPERATIONS_TOTAL
            .with_label_values(&[app_type, "prune", "error"])
            .get();

        let recorder = make_recorder(&client);
        let obj_ref = app.object_ref(&());
        let mock_uri = mock_server.uri();
        let result = maybe_run_backup(&client, &app, &recorder, &obj_ref, Some(&mock_uri)).await;

        let status = result.expect("should return Some(BackupStatus) on success");
        assert_eq!(status.last_backup_result.as_deref(), Some("success"));

        let after = crate::metrics::BACKUP_OPERATIONS_TOTAL
            .with_label_values(&[app_type, "prune", "error"])
            .get();
        assert_eq!(after, before + 1);
    }

    #[tokio::test]
    async fn maybe_run_backup_retention_zero_prunes_all() {
        use servarr_crds::BackupSpec;
        use wiremock::matchers::{method, path, path_regex};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.backup = Some(BackupSpec {
            enabled: true,
            schedule: "0 3 * * *".into(),
            retention_count: 0,
        });
        app.spec.api_key_secret = Some("sonarr-key".into());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        mount_backup_command(&mock_server).await;

        // retention_count=0 → every existing backup must be pruned.
        Mock::given(method("GET"))
            .and(path("/api/v3/system/backup"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                { "id": 1, "name": "a.zip", "path": "/config/Backups/a.zip", "size": 1, "time": "2026-06-24T03:00:00Z" },
                { "id": 2, "name": "b.zip", "path": "/config/Backups/b.zip", "size": 1, "time": "2026-06-25T03:00:00Z" }
            ])))
            .mount(&mock_server)
            .await;

        Mock::given(method("DELETE"))
            .and(path_regex(r"/api/v3/system/backup/\d+"))
            .respond_with(ResponseTemplate::new(200))
            .expect(2)
            .mount(&mock_server)
            .await;

        let recorder = make_recorder(&client);
        let obj_ref = app.object_ref(&());
        let mock_uri = mock_server.uri();

        let result = maybe_run_backup(&client, &app, &recorder, &obj_ref, Some(&mock_uri)).await;
        let status = result.expect("should return Some(BackupStatus) on success");
        assert_eq!(status.last_backup_result.as_deref(), Some("success"));
        assert_eq!(
            status.backup_count, 0,
            "retention_count=0 clamps backup_count to 0"
        );
    }

    #[tokio::test]
    async fn maybe_run_backup_create_fails_returns_error_status() {
        use servarr_crds::BackupSpec;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.backup = Some(BackupSpec {
            enabled: true,
            schedule: "0 3 * * *".into(),
            retention_count: 5,
        });
        app.spec.api_key_secret = Some("sonarr-key".into());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        // POST /api/v3/command → 500
        mount_backup_list_once(&mock_server, json!([])).await;
        Mock::given(method("POST"))
            .and(path("/api/v3/command"))
            .respond_with(ResponseTemplate::new(500).set_body_string("internal error"))
            .mount(&mock_server)
            .await;

        let recorder = make_recorder(&client);
        let obj_ref = app.object_ref(&());
        let mock_uri = mock_server.uri();

        let result = maybe_run_backup(&client, &app, &recorder, &obj_ref, Some(&mock_uri)).await;
        let status = result.expect("should return Some(BackupStatus) on failure");
        let msg = status
            .last_backup_result
            .expect("should have error message");
        assert!(
            msg.starts_with("error:"),
            "expected 'error:' prefix in: {msg}"
        );
    }

    #[tokio::test]
    async fn maybe_run_backup_create_fails_sanitizes_response_body() {
        use servarr_crds::BackupSpec;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.backup = Some(BackupSpec {
            enabled: true,
            schedule: "0 3 * * *".into(),
            retention_count: 5,
        });
        app.spec.api_key_secret = Some("sonarr-key".into());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        // Response body simulates upstream leaking internal detail that must
        // never reach a tenant-visible Event or status field (#398).
        mount_backup_list_once(&mock_server, json!([])).await;
        Mock::given(method("POST"))
            .and(path("/api/v3/command"))
            .respond_with(
                ResponseTemplate::new(500)
                    .set_body_string("stack trace: /etc/sonarr/secrets.db line 42"),
            )
            .mount(&mock_server)
            .await;

        let recorder = make_recorder(&client);
        let obj_ref = app.object_ref(&());
        let mock_uri = mock_server.uri();

        let result = maybe_run_backup(&client, &app, &recorder, &obj_ref, Some(&mock_uri)).await;
        let status = result.expect("should return Some(BackupStatus) on failure");
        let msg = status
            .last_backup_result
            .expect("should have error message");
        assert!(
            !msg.contains("/etc/sonarr/secrets.db"),
            "raw response body must not leak into status, got: {msg}"
        );
        assert!(
            msg.contains("HTTP API error (status: 500)"),
            "expected log_summary()'s sanitized form in: {msg}"
        );
    }

    // ---- seerr_sync_exists ----

    /// Mounts a Seerr and one readable or unreadable *arr app, then runs the Seerr sync.
    async fn run_seerr_sync(
        mock_server: &MockServer,
        app_type: AppType,
        key_status: u16,
    ) -> String {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, ResponseTemplate};

        let client = build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);
        let mut seerr = make_test_app("my-seerr", "test", AppType::Seerr);
        seerr.spec.api_key_secret = Some("seerr-key".to_string());
        let mut arr = make_test_app("my-arr", "test", app_type);
        arr.spec.api_key_secret = Some("arr-key".to_string());

        let secret = json!({
            "apiVersion": "v1", "kind": "Secret",
            "metadata": { "name": "seerr-key", "namespace": "test" },
            "data": { "api-key": "c29uYXJyLWtleQ==" }
        });
        for (name, status) in [("seerr-key", 200), ("arr-key", key_status)] {
            Mock::given(method("GET"))
                .and(path(format!("/api/v1/namespaces/test/secrets/{name}")))
                .respond_with(ResponseTemplate::new(status).set_body_json(secret.clone()))
                .mount(mock_server)
                .await;
        }
        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": [arr]
            })))
            .mount(mock_server)
            .await;

        let obj_ref = seerr.object_ref(&());
        let uri = mock_server.uri();
        sync_seerr_servers(&client, &seerr, "test", &recorder, &obj_ref, Some(&uri))
            .await
            .expect_err("the sync must report the failure")
            .to_string()
    }

    #[tokio::test]
    async fn sync_seerr_servers_keeps_servers_when_an_app_cannot_be_read() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/settings/sonarr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&mock_server)
            .await;
        Mock::given(method("GET"))
            .and(path("/settings/radarr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
                "id": 1, "name": "my-arr", "hostname": "my-arr.test.svc", "port": 7878,
                "apiKey": "k", "useSsl": false, "activeProfileId": 1,
                "activeProfileName": "p", "activeDirectory": "/movies", "is4k": false,
                "minimumAvailability": "released", "isDefault": true
            }])))
            .mount(&mock_server)
            .await;
        Mock::given(method("DELETE"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&mock_server)
            .await;

        let message = run_seerr_sync(&mock_server, AppType::Radarr, 403).await;
        assert!(
            message.contains("cannot read the API key Secret"),
            "{message}"
        );
    }

    #[tokio::test]
    async fn sync_seerr_servers_reports_a_server_that_cannot_be_added() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        for kind in ["sonarr", "radarr"] {
            Mock::given(method("GET"))
                .and(path(format!("/settings/{kind}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
                .mount(&mock_server)
                .await;
        }
        Mock::given(method("POST"))
            .and(path("/settings/sonarr"))
            .respond_with(ResponseTemplate::new(400))
            .mount(&mock_server)
            .await;

        let message = run_seerr_sync(&mock_server, AppType::Sonarr, 200).await;
        assert!(message.contains("add my-arr"), "{message}");
    }

    /// Mount the shared Seerr sync mocks and run one sync pass.
    ///
    /// The caller mounts the discovered apps' API key Secrets and any
    /// add/update/remove response mocks before calling this helper.
    async fn run_seerr_sync_pass(
        mock_server: &MockServer,
        seerr: &ServarrApp,
        arr_items: serde_json::Value,
        existing_sonarr: serde_json::Value,
        existing_radarr: serde_json::Value,
    ) -> Result<(), String> {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, ResponseTemplate};

        let client = build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/seerr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "seerr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": arr_items
            })))
            .mount(mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/settings/sonarr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(existing_sonarr))
            .mount(mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/settings/radarr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(existing_radarr))
            .mount(mock_server)
            .await;

        let obj_ref = seerr.object_ref(&());
        let uri = mock_server.uri();
        match sync_seerr_servers(&client, seerr, "test", &recorder, &obj_ref, Some(&uri)).await {
            Ok(()) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    /// A discovered Sonarr and Radarr with no existing registration take the
    /// add path in Seerr. Both must be created.
    #[tokio::test]
    async fn sync_seerr_servers_adds_sonarr_and_radarr() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;

        let mut seerr = make_test_app("my-seerr", "test", AppType::Seerr);
        seerr.spec.api_key_secret = Some("seerr-key".to_string());

        for name in ["sonarr-key", "radarr-key"] {
            Mock::given(method("GET"))
                .and(path(format!("/api/v1/namespaces/test/secrets/{name}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "apiVersion": "v1", "kind": "Secret",
                    "metadata": { "name": name, "namespace": "test" },
                    "data": { "api-key": "c29uYXJyLWtleQ==" }
                })))
                .mount(&mock_server)
                .await;
        }

        let arr_items = json!([
            {
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrApp",
                "metadata": {
                    "name": "my-sonarr", "namespace": "test",
                    "uid": "sonarr-uid", "resourceVersion": "1"
                },
                "spec": { "app": "Sonarr", "apiKeySecret": "sonarr-key" }
            },
            {
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrApp",
                "metadata": {
                    "name": "my-radarr", "namespace": "test",
                    "uid": "radarr-uid", "resourceVersion": "1"
                },
                "spec": { "app": "Radarr", "apiKeySecret": "radarr-key" }
            }
        ]);

        Mock::given(method("POST"))
            .and(path("/settings/sonarr"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "id": 1, "name": "my-sonarr", "hostname": "my-sonarr.test.svc",
                "port": 8989, "apiKey": "k", "useSsl": false, "activeProfileId": 1,
                "activeProfileName": "p", "activeDirectory": "/tv", "is4k": false,
                "enableSeasonFolders": true, "isDefault": false
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        Mock::given(method("POST"))
            .and(path("/settings/radarr"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "id": 2, "name": "my-radarr", "hostname": "my-radarr.test.svc",
                "port": 7878, "apiKey": "k", "useSsl": false, "activeProfileId": 1,
                "activeProfileName": "p", "activeDirectory": "/movies", "is4k": false,
                "minimumAvailability": "released", "isDefault": false
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        let result =
            run_seerr_sync_pass(&mock_server, &seerr, arr_items, json!([]), json!([])).await;
        assert!(result.is_ok(), "{:?}", result);
    }

    /// An existing registration that matches a discovered app by hostname and
    /// port takes the update path, not the add path.
    #[tokio::test]
    async fn sync_seerr_servers_updates_existing_servers() {
        use wiremock::matchers::{method, path, path_regex};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;

        let mut seerr = make_test_app("my-seerr", "test", AppType::Seerr);
        seerr.spec.api_key_secret = Some("seerr-key".to_string());

        for name in ["sonarr-key", "radarr-key"] {
            Mock::given(method("GET"))
                .and(path(format!("/api/v1/namespaces/test/secrets/{name}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "apiVersion": "v1", "kind": "Secret",
                    "metadata": { "name": name, "namespace": "test" },
                    "data": { "api-key": "c29uYXJyLWtleQ==" }
                })))
                .mount(&mock_server)
                .await;
        }

        let arr_items = json!([
            {
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrApp",
                "metadata": {
                    "name": "my-sonarr", "namespace": "test",
                    "uid": "sonarr-uid", "resourceVersion": "1"
                },
                "spec": { "app": "Sonarr", "apiKeySecret": "sonarr-key" }
            },
            {
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrApp",
                "metadata": {
                    "name": "my-radarr", "namespace": "test",
                    "uid": "radarr-uid", "resourceVersion": "1"
                },
                "spec": { "app": "Radarr", "apiKeySecret": "radarr-key" }
            }
        ]);

        // Seerr already holds both servers, matching the discovered apps.
        let existing_sonarr = json!([{
            "id": 3, "name": "my-sonarr", "hostname": "my-sonarr.test.svc",
            "port": 8989, "apiKey": "old-key", "useSsl": false, "activeProfileId": 1,
            "activeProfileName": "p", "activeDirectory": "/tv", "is4k": false,
            "enableSeasonFolders": true, "isDefault": false
        }]);
        let existing_radarr = json!([{
            "id": 4, "name": "my-radarr", "hostname": "my-radarr.test.svc",
            "port": 7878, "apiKey": "old-key", "useSsl": false, "activeProfileId": 1,
            "activeProfileName": "p", "activeDirectory": "/movies", "is4k": false,
            "minimumAvailability": "released", "isDefault": false
        }]);

        Mock::given(method("PUT"))
            .and(path_regex("/settings/sonarr/3"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": 3, "name": "my-sonarr", "hostname": "my-sonarr.test.svc",
                "port": 8989, "apiKey": "k", "useSsl": false, "activeProfileId": 1,
                "activeProfileName": "p", "activeDirectory": "/tv", "is4k": false,
                "enableSeasonFolders": true, "isDefault": false
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        Mock::given(method("PUT"))
            .and(path_regex("/settings/radarr/4"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": 4, "name": "my-radarr", "hostname": "my-radarr.test.svc",
                "port": 7878, "apiKey": "k", "useSsl": false, "activeProfileId": 1,
                "activeProfileName": "p", "activeDirectory": "/movies", "is4k": false,
                "minimumAvailability": "released", "isDefault": false
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        // No Seerr server add may fire: both servers already exist. The matcher
        // stays on the Seerr settings path, because the success event is a
        // separate POST that this test does not mock.
        Mock::given(method("POST"))
            .and(path_regex("/settings/(sonarr|radarr)"))
            .respond_with(ResponseTemplate::new(201))
            .expect(0)
            .mount(&mock_server)
            .await;

        let result = run_seerr_sync_pass(
            &mock_server,
            &seerr,
            arr_items,
            existing_sonarr,
            existing_radarr,
        )
        .await;
        assert!(result.is_ok(), "{:?}", result);
    }

    /// A Seerr registration that no discovered app matches is stale and must be
    /// removed when auto-remove is on.
    #[tokio::test]
    async fn sync_seerr_servers_removes_stale_servers() {
        use wiremock::matchers::{method, path, path_regex};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;

        let mut seerr = make_test_app("my-seerr", "test", AppType::Seerr);
        seerr.spec.api_key_secret = Some("seerr-key".to_string());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        let arr_items = json!([
            {
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrApp",
                "metadata": {
                    "name": "my-sonarr", "namespace": "test",
                    "uid": "sonarr-uid", "resourceVersion": "1"
                },
                "spec": { "app": "Sonarr", "apiKeySecret": "sonarr-key" }
            }
        ]);

        // Seerr holds a stale Sonarr that no discovered app matches.
        let existing_sonarr = json!([{
            "id": 9, "name": "old-sonarr", "hostname": "old-sonarr.test.svc",
            "port": 8989, "apiKey": "old-key", "useSsl": false, "activeProfileId": 1,
            "activeProfileName": "p", "activeDirectory": "/tv", "is4k": false,
            "enableSeasonFolders": true, "isDefault": false
        }]);

        // The discovered Sonarr is added.
        Mock::given(method("POST"))
            .and(path("/settings/sonarr"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "id": 1, "name": "my-sonarr", "hostname": "my-sonarr.test.svc",
                "port": 8989, "apiKey": "k", "useSsl": false, "activeProfileId": 1,
                "activeProfileName": "p", "activeDirectory": "/tv", "is4k": false,
                "enableSeasonFolders": true, "isDefault": false
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        // The stale Sonarr is removed.
        Mock::given(method("DELETE"))
            .and(path_regex("/settings/sonarr/9"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": 9, "name": "old-sonarr", "hostname": "old-sonarr.test.svc",
                "port": 8989, "apiKey": "old-key", "useSsl": false, "activeProfileId": 1,
                "activeProfileName": "p", "activeDirectory": "/tv", "is4k": false,
                "enableSeasonFolders": true, "isDefault": false
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        let result =
            run_seerr_sync_pass(&mock_server, &seerr, arr_items, existing_sonarr, json!([])).await;
        assert!(result.is_ok(), "{:?}", result);
    }

    /// A 4K instance takes the four_k defaults branch for both Sonarr and
    /// Radarr, not the plain defaults branch.
    #[tokio::test]
    async fn sync_seerr_servers_uses_four_k_defaults() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;

        let mut seerr = make_test_app("my-seerr", "test", AppType::Seerr);
        seerr.spec.api_key_secret = Some("seerr-key".to_string());

        for name in ["sonarr-key", "radarr-key"] {
            Mock::given(method("GET"))
                .and(path(format!("/api/v1/namespaces/test/secrets/{name}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "apiVersion": "v1", "kind": "Secret",
                    "metadata": { "name": name, "namespace": "test" },
                    "data": { "api-key": "c29uYXJyLWtleQ==" }
                })))
                .mount(&mock_server)
                .await;
        }

        // Both apps carry the "4k" instance label.
        let arr_items = json!([
            {
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrApp",
                "metadata": {
                    "name": "my-sonarr", "namespace": "test",
                    "uid": "sonarr-uid", "resourceVersion": "1"
                },
                "spec": { "app": "Sonarr", "apiKeySecret": "sonarr-key", "instance": "4k" }
            },
            {
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrApp",
                "metadata": {
                    "name": "my-radarr", "namespace": "test",
                    "uid": "radarr-uid", "resourceVersion": "1"
                },
                "spec": { "app": "Radarr", "apiKeySecret": "radarr-key", "instance": "4k" }
            }
        ]);

        Mock::given(method("POST"))
            .and(path("/settings/sonarr"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "id": 1, "name": "my-sonarr", "hostname": "my-sonarr.test.svc",
                "port": 8989, "apiKey": "k", "useSsl": false, "activeProfileId": 1,
                "activeProfileName": "p", "activeDirectory": "/tv", "is4k": true,
                "enableSeasonFolders": true, "isDefault": false
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        Mock::given(method("POST"))
            .and(path("/settings/radarr"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "id": 2, "name": "my-radarr", "hostname": "my-radarr.test.svc",
                "port": 7878, "apiKey": "k", "useSsl": false, "activeProfileId": 1,
                "activeProfileName": "p", "activeDirectory": "/movies", "is4k": true,
                "minimumAvailability": "released", "isDefault": false
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        let result =
            run_seerr_sync_pass(&mock_server, &seerr, arr_items, json!([]), json!([])).await;
        assert!(result.is_ok(), "{:?}", result);
    }

    /// A Seerr app_config supplies the default profile and directory settings
    /// used when registering a discovered server.
    #[tokio::test]
    async fn sync_seerr_servers_applies_seerr_config_defaults() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;

        let mut seerr = make_test_app("my-seerr", "test", AppType::Seerr);
        seerr.spec.api_key_secret = Some("seerr-key".to_string());
        seerr.spec.app_config = Some(AppConfig::Seerr(Box::new(servarr_crds::SeerrConfig {
            sonarr: Some(servarr_crds::SeerrServerDefaults {
                profile_id: 2.0,
                profile_name: "HD-1080p".into(),
                root_folder: "/tv".into(),
                minimum_availability: None,
                enable_season_folders: Some(false),
                four_k: None,
            }),
            radarr: Some(servarr_crds::SeerrServerDefaults {
                profile_id: 3.0,
                profile_name: "Ultra-HD".into(),
                root_folder: "/movies".into(),
                minimum_availability: Some("announced".into()),
                enable_season_folders: None,
                four_k: None,
            }),
            migrate_config_ownership: false,
        })));

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        let arr_items = json!([
            {
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrApp",
                "metadata": {
                    "name": "my-sonarr", "namespace": "test",
                    "uid": "sonarr-uid", "resourceVersion": "1"
                },
                "spec": { "app": "Sonarr", "apiKeySecret": "sonarr-key" }
            }
        ]);

        Mock::given(method("POST"))
            .and(path("/settings/sonarr"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "id": 1, "name": "my-sonarr", "hostname": "my-sonarr.test.svc",
                "port": 8989, "apiKey": "k", "useSsl": false, "activeProfileId": 2,
                "activeProfileName": "HD-1080p", "activeDirectory": "/tv", "is4k": false,
                "enableSeasonFolders": false, "isDefault": false
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        let result =
            run_seerr_sync_pass(&mock_server, &seerr, arr_items, json!([]), json!([])).await;
        assert!(result.is_ok(), "{:?}", result);
    }

    /// A failure to list the existing Sonarr servers is reported, not swallowed.
    #[tokio::test]
    async fn sync_seerr_servers_reports_a_list_failure() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);

        let mut seerr = make_test_app("my-seerr", "test", AppType::Seerr);
        seerr.spec.api_key_secret = Some("seerr-key".to_string());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/seerr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "seerr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": { "resourceVersion": "1" },
                "items": []
            })))
            .mount(&mock_server)
            .await;

        // Seerr rejects the list request.
        Mock::given(method("GET"))
            .and(path("/settings/sonarr"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock_server)
            .await;

        let obj_ref = seerr.object_ref(&());
        let uri = mock_server.uri();
        let result =
            sync_seerr_servers(&client, &seerr, "test", &recorder, &obj_ref, Some(&uri)).await;
        let message = result
            .expect_err("the sync must report the list failure")
            .to_string();
        assert!(
            message.contains("failed to list Seerr Sonarr servers"),
            "{message}"
        );
    }

    #[tokio::test]
    async fn seerr_sync_exists_returns_true_when_seerr_with_sync() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": {},
                "items": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "metadata": {
                        "name": "seerr",
                        "namespace": "test",
                        "uid": "seerr-uid",
                        "resourceVersion": "1"
                    },
                    "spec": {
                        "app": "Seerr",
                        "seerrSync": { "enabled": true }
                    }
                }]
            })))
            .mount(&mock_server)
            .await;

        let result = seerr_sync_exists(&client, "test").await;
        assert!(
            result,
            "should return true when Seerr with sync.enabled exists"
        );
    }

    #[tokio::test]
    async fn seerr_sync_exists_returns_false_when_no_seerr() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": {},
                "items": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "metadata": {
                        "name": "sonarr",
                        "namespace": "test",
                        "uid": "sonarr-uid",
                        "resourceVersion": "1"
                    },
                    "spec": { "app": "Sonarr" }
                }]
            })))
            .mount(&mock_server)
            .await;

        let result = seerr_sync_exists(&client, "test").await;
        assert!(!result, "should return false when no Seerr exists");
    }

    #[tokio::test]
    async fn seerr_sync_exists_returns_false_when_sync_disabled() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": {},
                "items": [{
                    "apiVersion": "servarr.dev/v1alpha1",
                    "kind": "ServarrApp",
                    "metadata": {
                        "name": "seerr",
                        "namespace": "test",
                        "uid": "seerr-uid",
                        "resourceVersion": "1"
                    },
                    "spec": {
                        "app": "Seerr",
                        "seerrSync": { "enabled": false }
                    }
                }]
            })))
            .mount(&mock_server)
            .await;

        let result = seerr_sync_exists(&client, "test").await;
        assert!(!result, "should return false when Seerr sync is disabled");
    }

    #[tokio::test]
    async fn seerr_sync_exists_returns_false_on_api_error() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(500).set_body_json(json!({
                "apiVersion": "v1",
                "kind": "Status",
                "metadata": {},
                "status": "Failure",
                "message": "internal error",
                "reason": "InternalError",
                "code": 500
            })))
            .mount(&mock_server)
            .await;

        let result = seerr_sync_exists(&client, "test").await;
        assert!(!result, "should return false on API error");
    }

    // ---- maybe_restore_backup ----

    #[tokio::test]
    async fn maybe_restore_backup_unsupported_app_type_returns_ok() {
        let mock_server = wiremock::MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);

        // Seerr is not in Sonarr|Radarr|Lidarr|Prowlarr → returns Ok immediately
        let app = make_test_app("my-seerr", "test", AppType::Seerr);
        let obj_ref = app.object_ref(&());
        let mock_uri = mock_server.uri();

        let result =
            maybe_restore_backup(&client, &app, "42", &recorder, &obj_ref, Some(&mock_uri)).await;

        assert!(result.is_ok(), "should return Ok for unsupported app type");
        let requests = mock_server.received_requests().await.unwrap_or_default();
        assert!(
            requests.is_empty(),
            "no HTTP calls expected for unsupported app type"
        );
    }

    #[tokio::test]
    async fn maybe_restore_backup_invalid_restore_id_returns_err() {
        let mock_server = wiremock::MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);

        let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        let obj_ref = app.object_ref(&());
        let mock_uri = mock_server.uri();

        let result = maybe_restore_backup(
            &client,
            &app,
            "not-a-number",
            &recorder,
            &obj_ref,
            Some(&mock_uri),
        )
        .await;

        assert!(
            result.is_err(),
            "should return Err for non-integer restore ID"
        );
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("invalid restore-from value"),
            "expected parse error message, got: {msg}"
        );
    }

    #[tokio::test]
    async fn maybe_restore_backup_success() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let recorder = make_recorder(&client);

        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.api_key_secret = Some("sonarr-key".to_string());

        let deploy_response = json!({
            "apiVersion": "apps/v1", "kind": "Deployment",
            "metadata": {
                "name": "my-sonarr", "namespace": "test",
                "uid": "deploy-uid", "resourceVersion": "101"
            },
            "spec": {
                "selector": { "matchLabels": { "app": "my-sonarr" } },
                "template": {
                    "metadata": { "labels": { "app": "my-sonarr" } },
                    "spec": { "containers": [{ "name": "sonarr", "image": "sonarr:latest" }] }
                }
            },
            "status": { "readyReplicas": 0 }
        });

        // Scale down + scale up: both PATCH the same deployment path
        Mock::given(method("PATCH"))
            .and(path("/apis/apps/v1/namespaces/test/deployments/my-sonarr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(deploy_response.clone()))
            .expect(2)
            .mount(&mock_server)
            .await;

        // Termination-wait GET — readyReplicas=0 breaks loop on first poll
        Mock::given(method("GET"))
            .and(path("/apis/apps/v1/namespaces/test/deployments/my-sonarr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(deploy_response))
            .expect(1)
            .mount(&mock_server)
            .await;

        // Secret for try_restore
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        // Restore API call
        Mock::given(method("POST"))
            .and(path("/api/v3/system/backup/restore/42"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&mock_server)
            .await;

        // Remove restore-from annotation on ServarrApp
        Mock::given(method("PATCH"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps/my-sonarr",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
                "metadata": { "name": "my-sonarr", "namespace": "test", "resourceVersion": "2" },
                "spec": { "app": "Sonarr" }
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        let obj_ref = app.object_ref(&());
        let mock_uri = mock_server.uri();

        let result =
            maybe_restore_backup(&client, &app, "42", &recorder, &obj_ref, Some(&mock_uri)).await;

        assert!(
            result.is_ok(),
            "expected Ok from maybe_restore_backup, got: {:?}",
            result
        );
    }

    // ---- result_to_condition tests ----

    #[test]
    fn result_to_condition_error_branch() {
        let spec = ConditionSpec {
            condition_type: "AppHealthy",
            ok_reason: "AllGood",
            ok_message: TenantSafeMessage::new("everything is fine"),
            fail_reason: "SomethingBroke",
            fail_log: "reconcile failed",
        };
        let result: Result<(), TenantSafeMessage> =
            Err(TenantSafeMessage::new("boom goes the dynamite".to_string()));
        let cond = result_to_condition(result, spec, "my-app", "2024-01-01T00:00:00Z");
        assert_eq!(cond.status, "False");
        assert_eq!(cond.reason, "SomethingBroke");
        assert!(
            cond.message.contains("boom"),
            "message should contain error: {}",
            cond.message
        );
    }

    // ---- sync_admin_credentials error paths ----

    #[tokio::test]
    async fn sync_admin_credentials_username_secret_not_found() {
        use servarr_crds::AdminCredentialsSpec;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.admin_credentials = Some(AdminCredentialsSpec {
            secret_name: "admin-creds".into(),
        });

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/admin-creds"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({
                "kind": "Status", "apiVersion": "v1",
                "status": "Failure", "reason": "NotFound", "code": 404
            })))
            .mount(&mock_server)
            .await;

        let result = sync_admin_credentials(&client, &app, None, None, None).await;
        let cond = result.expect("should return Some(Condition) on secret read error");
        assert_eq!(cond.status, "Unknown");
        assert_eq!(cond.reason, "SecretReadError");
    }

    #[tokio::test]
    async fn sync_admin_credentials_password_key_missing() {
        use servarr_crds::AdminCredentialsSpec;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.admin_credentials = Some(AdminCredentialsSpec {
            secret_name: "admin-creds".into(),
        });

        // Secret has "username" key but no "password" — second read_secret_key call fails
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/admin-creds"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "admin-creds", "namespace": "test" },
                "data": { "username": "dXNlcg==" }
            })))
            .mount(&mock_server)
            .await;

        let result = sync_admin_credentials(&client, &app, None, None, None).await;
        let cond = result.expect("should return Some(Condition) when password key is missing");
        assert_eq!(cond.status, "Unknown");
        assert_eq!(cond.reason, "SecretReadError");
    }

    // ---- check_api_health error path ----

    #[tokio::test]
    async fn check_api_health_secret_not_found() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.api_key_secret = Some("missing-api-key".into());
        app.spec.api_health_check = Some(servarr_crds::ApiHealthCheckSpec {
            enabled: true,
            interval_seconds: None,
            auto_remove_orphaned_torrents: false,
        });

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/missing-api-key"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({
                "kind": "Status", "apiVersion": "v1",
                "status": "Failure", "reason": "NotFound", "code": 404
            })))
            .mount(&mock_server)
            .await;

        let (health_cond, update_cond) = check_api_health(&client, &app, None, None, None).await;
        let cond = health_cond.expect("should return Some(Condition) when secret not found");
        assert_eq!(cond.status, "Unknown");
        assert_eq!(cond.reason, "SecretReadError");
        assert!(update_cond.is_none());
    }

    // ---- maybe_run_backup invalid cron ----

    #[tokio::test]
    async fn maybe_run_backup_invalid_cron_schedule() {
        use servarr_crds::BackupSpec;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.backup = Some(BackupSpec {
            enabled: true,
            schedule: "not-a-cron".into(),
            ..Default::default()
        });
        app.spec.api_key_secret = Some("sonarr-key".into());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        let recorder = make_recorder(&client);
        let obj_ref = app.object_ref(&());

        let result = maybe_run_backup(&client, &app, &recorder, &obj_ref, None).await;
        let status = result.expect("should return Some(BackupStatus) on invalid schedule");
        let msg = status
            .last_backup_result
            .expect("should have error message");
        assert!(
            msg.contains("invalid schedule"),
            "expected 'invalid schedule' in: {msg}"
        );
    }

    // ---- try_restore API failure ----

    #[tokio::test]
    async fn try_restore_api_call_fails() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.api_key_secret = Some("sonarr-key".into());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("POST"))
            .and(path("/api/v3/system/backup/restore/42"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock_server)
            .await;

        let recorder = make_recorder(&client);
        let obj_ref = app.object_ref(&());
        let mock_uri = mock_server.uri();

        let result = try_restore(&client, &app, 42, &recorder, &obj_ref, Some(&mock_uri)).await;

        assert!(result.is_err(), "expected Err when restore API call fails");
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("restore API call failed"),
            "got: {err_msg}"
        );
    }

    #[tokio::test]
    async fn try_restore_sanitizes_response_body() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.api_key_secret = Some("sonarr-key".into());

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/sonarr-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "sonarr-key", "namespace": "test" },
                "data": { "api-key": "c29uYXJyLWtleQ==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("POST"))
            .and(path("/api/v3/system/backup/restore/42"))
            .respond_with(
                ResponseTemplate::new(500).set_body_string("stack trace: /etc/sonarr/secrets.db"),
            )
            .mount(&mock_server)
            .await;

        let recorder = make_recorder(&client);
        let obj_ref = app.object_ref(&());
        let mock_uri = mock_server.uri();

        let result = try_restore(&client, &app, 42, &recorder, &obj_ref, Some(&mock_uri)).await;

        assert!(result.is_err(), "expected Err when restore API call fails");
        let err_msg = result.unwrap_err().to_string();
        assert!(
            !err_msg.contains("/etc/sonarr/secrets.db"),
            "raw response body must not leak into the returned error, got: {err_msg}"
        );
        // restore_backup() goes through the generated SDK client. #406 made
        // map_sdk_err preserve the real upstream status instead of flattening to
        // 0 (see the matching comment on check_api_health_sanitizes_response_body)
        // — the mock returns 500, so that's what should show up here.
        assert!(
            err_msg.contains("HTTP API error (status: 500)"),
            "expected log_summary()'s sanitized form in: {err_msg}"
        );
    }

    #[tokio::test]
    async fn sync_admin_credentials_transmission_fails_when_no_credentials_are_asked() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-transmission", "test", AppType::Transmission);
        app.spec.admin_credentials = Some(servarr_crds::AdminCredentialsSpec {
            secret_name: "admin-creds".into(),
        });

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/admin-creds"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "admin-creds", "namespace": "test" },
                "data": { "username": "dXNlcg==", "password": "cGFzcw==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "result": "success",
                "arguments": {
                    "version": "4.0.0", "rpc-version": 17,
                    "rpc-version-minimum": 1, "download-dir": "/downloads",
                    "config-dir": "/config"
                }
            })))
            .mount(&mock_server)
            .await;

        let mock_uri = mock_server.uri();
        let result = sync_admin_credentials(&client, &app, Some(&mock_uri), None, None).await;

        let cond = result.expect("expected Some(Condition)");
        assert_eq!(cond.status, "False", "{}", cond.message);
        assert!(cond.message.contains("does not ask"), "{}", cond.message);
    }

    #[tokio::test]
    async fn sync_admin_credentials_transmission_auth_already_enabled() {
        use wiremock::matchers::{header_exists, method, path};
        use wiremock::{Mock, MockServer, Request, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-transmission", "test", AppType::Transmission);
        app.spec.admin_credentials = Some(servarr_crds::AdminCredentialsSpec {
            secret_name: "admin-creds".into(),
        });

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/admin-creds"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "admin-creds", "namespace": "test" },
                "data": { "username": "dXNlcg==", "password": "cGFzcw==" }
            })))
            .mount(&mock_server)
            .await;

        // The request without credentials gets 401; must not also match the
        // authenticated retry below, since wiremock picks the first matching mock.
        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(|req: &Request| !req.headers.contains_key("authorization"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&mock_server)
            .await;

        Mock::given(method("POST"))
            .and(path("/transmission/rpc"))
            .and(header_exists("authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "result": "success",
                "arguments": {
                    "version": "3.0.0", "rpc-version": 17,
                    "rpc-version-minimum": 1, "download-dir": "/downloads",
                    "config-dir": "/config"
                }
            })))
            .mount(&mock_server)
            .await;

        let mock_uri = mock_server.uri();
        let result = sync_admin_credentials(&client, &app, Some(&mock_uri), None, None).await;

        let cond = result.expect("expected Some(Condition)");
        assert_eq!(cond.status, "True", "expected True but got {}", cond.status);
    }

    #[tokio::test]
    async fn sync_admin_credentials_tautulli_success() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-tautulli", "test", AppType::Tautulli);
        app.spec.admin_credentials = Some(servarr_crds::AdminCredentialsSpec {
            secret_name: "admin-creds".into(),
        });

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/admin-creds"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "admin-creds", "namespace": "test" },
                "data": { "username": "dXNlcg==", "password": "cGFzcw==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v2"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&mock_server)
            .await;

        let mock_uri = mock_server.uri();
        let result = sync_admin_credentials(&client, &app, Some(&mock_uri), None, None).await;

        let cond = result.expect("expected Some(Condition)");
        assert_eq!(cond.status, "True", "expected True but got {}", cond.status);
    }

    #[tokio::test]
    async fn sync_admin_credentials_sonarr_success() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.admin_credentials = Some(servarr_crds::AdminCredentialsSpec {
            secret_name: "admin-creds".into(),
        });

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/admin-creds"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "admin-creds", "namespace": "test" },
                "data": { "username": "dXNlcg==", "password": "cGFzcw==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v3/config/host"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": 1, "authenticationMethod": "none", "username": "", "password": ""
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("PUT"))
            .and(path("/api/v3/config/host/1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": 1, "authenticationMethod": "forms",
                "username": "user", "password": "pass"
            })))
            .mount(&mock_server)
            .await;

        let mock_uri = mock_server.uri();
        let result = sync_admin_credentials(&client, &app, Some(&mock_uri), None, None).await;

        let cond = result.expect("expected Some(Condition)");
        assert_eq!(cond.status, "True", "expected True but got {}", cond.status);
    }

    #[tokio::test]
    async fn sync_admin_credentials_sonarr_401_returns_none() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.admin_credentials = Some(servarr_crds::AdminCredentialsSpec {
            secret_name: "admin-creds".into(),
        });

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/admin-creds"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "admin-creds", "namespace": "test" },
                "data": { "username": "dXNlcg==", "password": "cGFzcw==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v3/config/host"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&mock_server)
            .await;

        let mock_uri = mock_server.uri();
        let result = sync_admin_credentials(&client, &app, Some(&mock_uri), None, None).await;

        assert!(
            result.is_none(),
            "expected None when configure_admin returns 401"
        );
    }

    #[tokio::test]
    async fn sync_admin_credentials_sanitizes_response_body() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.admin_credentials = Some(servarr_crds::AdminCredentialsSpec {
            secret_name: "admin-creds".into(),
        });

        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/admin-creds"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": { "name": "admin-creds", "namespace": "test" },
                "data": { "username": "dXNlcg==", "password": "cGFzcw==" }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v3/config/host"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": 1, "authenticationMethod": "none", "username": "", "password": ""
            })))
            .mount(&mock_server)
            .await;

        // Simulates an upstream app echoing the submitted credential back in
        // a rejected-request body — exactly what log_summary() exists to
        // keep out of tenant-visible Conditions (#398 follow-up).
        Mock::given(method("PUT"))
            .and(path("/api/v3/config/host/1"))
            .respond_with(
                ResponseTemplate::new(400).set_body_string("rejected: password=pass leaked"),
            )
            .mount(&mock_server)
            .await;

        let mock_uri = mock_server.uri();
        let result = sync_admin_credentials(&client, &app, Some(&mock_uri), None, None).await;

        let cond = result.expect("expected Some(Condition)");
        assert_eq!(cond.status, "False");
        assert!(
            !cond.message.contains("password=pass"),
            "raw response body must not leak into the condition message, got: {}",
            cond.message
        );
        assert!(
            cond.message.contains("HTTP API error (status: 400)"),
            "expected log_summary()'s sanitized form in: {}",
            cond.message
        );
    }

    // ---- #428-430 pattern check: kube::Error::Api still keeps its status code ----

    /// For the `Api` variant specifically, `kube_err_summary` and `kube_err_public_summary`
    /// collapse to the same status-code string — this guards that equivalence, not the
    /// log-only-vs-tenant-safe distinction (see the `#437` tests below for that).
    #[tokio::test]
    async fn discover_namespace_apps_list_error_keeps_only_the_status_code() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "apiVersion": "v1",
                "kind": "Status",
                "metadata": {},
                "status": "Failure",
                "message": "servarrapps.servarr.dev is forbidden: User \
                            \"system:serviceaccount:kube-system:leak-marker-sa\" cannot list",
                "reason": "Forbidden",
                "code": 403
            })))
            .mount(&mock_server)
            .await;

        let err = discover_apps(&client, "test")
            .await
            .map(|d| d.apps)
            .expect_err("a 403 on the ServarrApp list must surface as an error")
            .to_string();

        assert!(err.contains("403"), "should keep the status code: {err}");
        assert!(
            !err.contains("leak-marker-sa"),
            "must not leak the API server's RBAC message: {err}"
        );
    }

    // ---- #437: tenant-visible kube::Error/SecretError sanitization ----

    /// A non-`Api` `kube::Error` is the only thing that tells `kube_err_summary` (log-safe) apart
    /// from `kube_err_public_summary` (tenant-safe): for `Api` both collapse to the same
    /// status-code string, but for every other variant the log-safe one passes `Display` through
    /// verbatim. A 200 whose body has the wrong shape yields a deserialization error whose
    /// `Display` embeds the offending value, so this marker reaches the caller if and only if the
    /// call site used the log-only sanitizer. The same applies to `SecretError::Kube`, which just
    /// delegates to the same two kube functions.
    const SERDE_LEAK_MARKER: &str = "leak-marker-bearer-tok-abc123";

    #[tokio::test]
    async fn discover_namespace_apps_list_error_collapses_non_api_kube_errors() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": {},
                "items": SERDE_LEAK_MARKER
            })))
            .mount(&mock_server)
            .await;

        let err = discover_apps(&client, "test")
            .await
            .map(|d| d.apps)
            .expect_err("a malformed list body must surface as an error")
            .to_string();

        assert!(
            err.contains("failed to list ServarrApps"),
            "should keep the call-site context: {err}"
        );
        assert!(
            !err.contains(SERDE_LEAK_MARKER),
            "must not pass a non-Api kube::Error's Display through to the tenant: {err}"
        );
    }

    #[tokio::test]
    async fn sync_prowlarr_apps_api_key_read_error_is_tenant_sanitized() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut prowlarr = make_test_app("my-prowlarr", "test", AppType::Prowlarr);
        prowlarr.spec.api_key_secret = Some("prowlarr-api-key".into());

        mount_secret_mock(
            &mock_server,
            "test",
            "prowlarr-api-key",
            json!(SERDE_LEAK_MARKER),
        )
        .await;

        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = prowlarr.object_ref(&());

        let err = sync_prowlarr_apps(&client, &prowlarr, "test", &recorder, &obj_ref, None)
            .await
            .expect_err("an unreadable API-key secret must surface as an error")
            .to_string();

        assert!(
            err.contains("failed to read Prowlarr API key"),
            "should keep the call-site context: {err}"
        );
        assert!(
            !err.contains(SERDE_LEAK_MARKER),
            "must not pass a SecretError::Kube wrapping a non-Api kube::Error through to the tenant: {err}"
        );
    }

    #[tokio::test]
    async fn sync_seerr_servers_api_key_read_error_is_tenant_sanitized() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut seerr = make_test_app("my-seerr", "test", AppType::Seerr);
        seerr.spec.api_key_secret = Some("seerr-api-key".into());

        mount_secret_mock(
            &mock_server,
            "test",
            "seerr-api-key",
            json!(SERDE_LEAK_MARKER),
        )
        .await;

        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = seerr.object_ref(&());

        let err = sync_seerr_servers(&client, &seerr, "test", &recorder, &obj_ref, None)
            .await
            .expect_err("an unreadable API-key secret must surface as an error")
            .to_string();

        assert!(
            err.contains("failed to read Seerr API key"),
            "should keep the call-site context: {err}"
        );
        assert!(
            !err.contains(SERDE_LEAK_MARKER),
            "must not pass a SecretError::Kube wrapping a non-Api kube::Error through to the tenant: {err}"
        );
    }

    #[tokio::test]
    async fn sync_bazarr_apps_api_key_read_error_is_tenant_sanitized() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let bazarr = make_test_app("my-bazarr", "test", AppType::Bazarr);
        let secret_name = servarr_resources::common::child_name(&bazarr, "api-key");

        mount_secret_mock(&mock_server, "test", &secret_name, json!(SERDE_LEAK_MARKER)).await;

        let err = sync_bazarr_apps(&client, &bazarr, "test", None)
            .await
            .expect_err("an unreadable API-key secret must surface as an error")
            .to_string();

        assert!(
            err.contains("failed to read Bazarr API key"),
            "should keep the call-site context: {err}"
        );
        assert!(
            !err.contains(SERDE_LEAK_MARKER),
            "must not pass a SecretError::Kube wrapping a non-Api kube::Error through to the tenant: {err}"
        );
    }

    #[tokio::test]
    async fn sync_maintainerr_servers_api_key_read_error_is_tenant_sanitized() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let maintainerr = make_test_app("my-maintainerr-2", "test", AppType::Maintainerr);
        let secret_name = servarr_resources::common::child_name(&maintainerr, "api-key");

        mount_secret_mock(&mock_server, "test", &secret_name, json!(SERDE_LEAK_MARKER)).await;

        let err = sync_maintainerr_servers(&client, &maintainerr, "test", None)
            .await
            .expect_err("an unreadable API-key secret must surface as an error")
            .to_string();

        assert!(
            err.contains("failed to read Maintainerr API key"),
            "should keep the call-site context: {err}"
        );
        assert!(
            !err.contains(SERDE_LEAK_MARKER),
            "must not pass a SecretError::Kube wrapping a non-Api kube::Error through to the tenant: {err}"
        );
    }

    #[tokio::test]
    async fn sync_subgen_jellyfin_list_error_collapses_non_api_kube_errors() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let subgen = make_test_app("my-subgen", "test", AppType::Subgen);

        Mock::given(method("GET"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrAppList",
                "metadata": {},
                "items": SERDE_LEAK_MARKER
            })))
            .mount(&mock_server)
            .await;

        let err = sync_subgen_jellyfin(&client, &subgen, "test", None)
            .await
            .expect_err("a malformed list body must surface as an error")
            .to_string();

        assert!(
            err.contains("failed to list ServarrApps"),
            "should keep the call-site context: {err}"
        );
        assert!(
            !err.contains(SERDE_LEAK_MARKER),
            "must not pass a non-Api kube::Error's Display through to the tenant: {err}"
        );
    }

    #[tokio::test]
    async fn try_restore_api_key_read_error_is_tenant_sanitized() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.api_key_secret = Some("sonarr-api-key".into());

        mount_secret_mock(
            &mock_server,
            "test",
            "sonarr-api-key",
            json!(SERDE_LEAK_MARKER),
        )
        .await;

        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());

        let err = try_restore(&client, &app, 1, &recorder, &obj_ref, None)
            .await
            .expect_err("an unreadable API-key secret must surface as an error")
            .to_string();

        assert!(
            err.contains("failed to read API key for restore"),
            "should keep the call-site context: {err}"
        );
        assert!(
            !err.contains(SERDE_LEAK_MARKER),
            "must not pass a SecretError::Kube wrapping a non-Api kube::Error through to the tenant: {err}"
        );
    }

    #[tokio::test]
    async fn maybe_run_backup_secret_read_error_sanitizes_backup_status() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut app = make_test_app("my-sonarr-backup", "test", AppType::Sonarr);
        app.spec.api_key_secret = Some("sonarr-backup-api-key".into());
        app.spec.backup = Some(servarr_crds::BackupSpec {
            enabled: true,
            schedule: "0 3 * * *".into(),
            retention_count: 5,
        });

        mount_secret_mock(
            &mock_server,
            "test",
            "sonarr-backup-api-key",
            json!(SERDE_LEAK_MARKER),
        )
        .await;

        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());

        let status = maybe_run_backup(&client, &app, &recorder, &obj_ref, None)
            .await
            .expect("a secret-read failure still yields a BackupStatus");
        let result = status
            .last_backup_result
            .expect("failure path always sets last_backup_result");

        assert!(
            result.contains("secret read error"),
            "should keep the call-site context: {result}"
        );
        assert!(
            !result.contains(SERDE_LEAK_MARKER),
            "must not pass a SecretError::Kube wrapping a non-Api kube::Error through to the tenant-visible status.backupStatus.lastBackupResult: {result}"
        );
    }

    // ---- finalizer cleanup CleanupFailed Event tests (#444) ----

    /// Seed used to prove the Warning Event message is tenant-safe: it can never
    /// appear in a sanitized summary, so its absence proves the raw message did
    /// not reach the Event.
    const CLEANUP_FAILED_SEED: &str = "CLEANUP-SEED-SECRET-TOKEN";

    /// Collect the bodies of all Event POSTs to the kube MockServer so tests can
    /// assert on the published Event (type, reason, note).
    async fn event_post_bodies(mock_server: &MockServer) -> Vec<serde_json::Value> {
        let mut bodies = Vec::new();
        for req in mock_server.received_requests().await.unwrap_or_default() {
            if req.method == wiremock::http::Method::POST
                && req.url.path() == "/apis/events.k8s.io/v1/namespaces/test/events"
                && let Ok(body) = serde_json::from_slice::<serde_json::Value>(&req.body)
            {
                bodies.push(body);
            }
        }
        bodies
    }

    /// Answer Event POSTs with a minimal events.k8s.io/v1 Event.
    async fn mount_event_post_mock(mock_server: &MockServer) {
        Mock::given(method("POST"))
            .and(path("/apis/events.k8s.io/v1/namespaces/test/events"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "apiVersion": "events.k8s.io/v1",
                "kind": "Event",
                "metadata": {
                    "name": "test-event",
                    "namespace": "test",
                    "uid": "event-uid-1",
                    "resourceVersion": "300"
                }
            })))
            .mount(mock_server)
            .await;
    }

    /// Answer a GET with a `kube::Error::Api` (a `Status` whose message carries
    /// `seed`) so the tenant-safe summary keeps only the status code.
    async fn mount_kube_status_error(
        mock_server: &MockServer,
        url_path: &str,
        code: u16,
        seed: &str,
    ) {
        Mock::given(method("GET"))
            .and(path(url_path))
            .respond_with(ResponseTemplate::new(code).set_body_json(json!({
                "apiVersion": "v1",
                "kind": "Status",
                "code": code,
                "message": format!("{url_path} is forbidden: {seed}"),
                "reason": "Forbidden"
            })))
            .mount(mock_server)
            .await;
    }

    /// A sync-enabled Prowlarr `ServarrApp` for a ServarrAppList, with an optional
    /// `apiKeySecret`.
    fn prowlarr_app_json(name: &str, api_key_secret: Option<&str>) -> serde_json::Value {
        let mut spec = serde_json::Map::new();
        spec.insert("app".into(), json!("Prowlarr"));
        spec.insert("prowlarrSync".into(), json!({ "enabled": true }));
        if let Some(secret) = api_key_secret {
            spec.insert("apiKeySecret".into(), json!(secret));
        }
        json!({
            "apiVersion": "servarr.dev/v1alpha1",
            "kind": "ServarrApp",
            "metadata": {
                "name": name,
                "namespace": "test",
                "uid": "prowlarr-uid",
                "resourceVersion": "1"
            },
            "spec": spec
        })
    }

    /// A sync-enabled Seerr `ServarrApp` for a ServarrAppList, with an optional
    /// `apiKeySecret`.
    fn seerr_app_json(name: &str, api_key_secret: Option<&str>) -> serde_json::Value {
        let mut spec = serde_json::Map::new();
        spec.insert("app".into(), json!("Seerr"));
        spec.insert("seerrSync".into(), json!({ "enabled": true }));
        if let Some(secret) = api_key_secret {
            spec.insert("apiKeySecret".into(), json!(secret));
        }
        json!({
            "apiVersion": "servarr.dev/v1alpha1",
            "kind": "ServarrApp",
            "metadata": {
                "name": name,
                "namespace": "test",
                "uid": "seerr-uid",
                "resourceVersion": "1"
            },
            "spec": spec
        })
    }

    /// A `kube::Error::Api` from the ServarrApp list call must emit exactly one
    /// `Warning`/`CleanupFailed` Event whose note is the tenant-safe status summary
    /// (not the seeded API-server message).
    #[tokio::test]
    async fn cleanup_prowlarr_registration_list_failure_emits_cleanup_failed_event() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;
        mount_kube_status_error(
            &mock_server,
            "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            403,
            CLEANUP_FAILED_SEED,
        )
        .await;

        let recorder = Recorder::new(client.clone(), "test".into());
        let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        let obj_ref = app.object_ref(&());

        let err = cleanup_prowlarr_registration(&client, &app, "test", &recorder, &obj_ref, None)
            .await
            .expect_err("a failed ServarrApp list must surface as an error");

        assert!(
            err.to_string().contains("failed to list ServarrApps"),
            "keep the call-site context: {err}"
        );

        let events = event_post_bodies(&mock_server).await;
        assert_eq!(events.len(), 1, "exactly one Event on failure: {events:?}");
        let event = &events[0];
        assert_eq!(event["type"], "Warning");
        assert_eq!(event["reason"], "CleanupFailed");
        // #669: the tenant-visible Event note deliberately does NOT vary by RetryOutlook (see
        // finish_cleanup's comment) -- that distinction is operator-log-only, so this stays an
        // exact match against the sanitized status summary alone.
        assert_eq!(event["note"], "Kubernetes API error (status: 403)");
        let note = event["note"].as_str().expect("note is a string");
        assert!(
            !note.contains(CLEANUP_FAILED_SEED),
            "Event note must be tenant-safe, got: {note}"
        );
    }

    /// No sync-enabled Prowlarr in the namespace is a skip: Ok and no Event.
    #[tokio::test]
    async fn cleanup_prowlarr_registration_no_sync_publishes_no_event() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;
        mount_servarrapps_list(&mock_server, json!([])).await;

        let recorder = Recorder::new(client.clone(), "test".into());
        let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        let obj_ref = app.object_ref(&());

        cleanup_prowlarr_registration(&client, &app, "test", &recorder, &obj_ref, None)
            .await
            .expect("no sync-enabled Prowlarr is a no-op success");

        assert!(
            event_post_bodies(&mock_server).await.is_empty(),
            "skip path must not publish any Event"
        );
    }

    /// A sync-enabled Prowlarr whose registered apps do not include this app's baseUrl is a
    /// skip: Ok and no Event.
    #[tokio::test]
    async fn cleanup_prowlarr_registration_no_matching_server_publishes_no_event() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;

        let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        mount_servarrapps_list(
            &mock_server,
            json!([prowlarr_app_json("my-prowlarr", Some("prowlarr-secret"))]),
        )
        .await;
        mount_secret_mock(
            &mock_server,
            "test",
            "prowlarr-secret",
            json!({ "api-key": "dGVzdC1rZXk=" }),
        )
        .await;

        let p_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/applications"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {
                    "id": 1,
                    "name": "other",
                    "fields": [{ "name": "baseUrl", "value": "http://other.svc:80" }]
                }
            ])))
            .mount(&p_server)
            .await;

        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());

        cleanup_prowlarr_registration_body(
            &client,
            &app,
            "test",
            &recorder,
            &obj_ref,
            Some(&p_server.uri()),
        )
        .await
        .expect("no matching registered application is a no-op success");

        assert!(
            event_post_bodies(&mock_server).await.is_empty(),
            "no-match skip path must not publish any Event"
        );
    }

    /// A `SecretError::Kube` from the Seerr API-key read must emit exactly one
    /// `Warning`/`CleanupFailed` Event with the tenant-safe status summary.
    #[tokio::test]
    async fn cleanup_seerr_registration_secret_read_failure_emits_cleanup_failed_event() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;
        mount_servarrapps_list(
            &mock_server,
            json!([seerr_app_json("my-seerr", Some("seerr-secret"))]),
        )
        .await;
        mount_kube_status_error(
            &mock_server,
            "/api/v1/namespaces/test/secrets/seerr-secret",
            403,
            CLEANUP_FAILED_SEED,
        )
        .await;

        let recorder = Recorder::new(client.clone(), "test".into());
        let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        let obj_ref = app.object_ref(&());

        let err = cleanup_seerr_registration(&client, &app, "test", &recorder, &obj_ref, None)
            .await
            .expect_err("a failed secret read must surface as an error");

        assert!(
            err.to_string().contains("failed to read Seerr API key"),
            "keep the call-site context: {err}"
        );

        let events = event_post_bodies(&mock_server).await;
        assert_eq!(events.len(), 1, "exactly one Event on failure: {events:?}");
        let event = &events[0];
        assert_eq!(event["type"], "Warning");
        assert_eq!(event["reason"], "CleanupFailed");
        // #669: see the sibling Prowlarr test -- RetryOutlook stays operator-log-only.
        assert_eq!(event["note"], "Kubernetes API error (status: 403)");
        let note = event["note"].as_str().expect("note is a string");
        assert!(
            !note.contains(CLEANUP_FAILED_SEED),
            "Event note must be tenant-safe, got: {note}"
        );
    }

    /// A sync-enabled Seerr with no `apiKeySecret` is a skip: Ok and no Event.
    #[tokio::test]
    async fn cleanup_seerr_registration_no_api_key_secret_publishes_no_event() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;
        mount_servarrapps_list(&mock_server, json!([seerr_app_json("my-seerr", None)])).await;

        let recorder = Recorder::new(client.clone(), "test".into());
        let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        let obj_ref = app.object_ref(&());

        cleanup_seerr_registration(&client, &app, "test", &recorder, &obj_ref, None)
            .await
            .expect("an Seerr with no apiKeySecret is a no-op success");

        assert!(
            event_post_bodies(&mock_server).await.is_empty(),
            "skip path must not publish any Event"
        );
    }

    /// A sync-enabled Seerr whose registered Sonarr servers do not include this app's
    /// hostname+port is a skip: Ok and no Event.
    #[tokio::test]
    async fn cleanup_seerr_registration_no_matching_server_publishes_no_event() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;

        let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        mount_servarrapps_list(
            &mock_server,
            json!([seerr_app_json("my-seerr", Some("seerr-secret"))]),
        )
        .await;
        mount_secret_mock(
            &mock_server,
            "test",
            "seerr-secret",
            json!({ "api-key": "dGVzdC1rZXk=" }),
        )
        .await;

        let o_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/settings/sonarr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
                "id": 1,
                "name": "Other",
                "hostname": "other.test.svc",
                "port": 9999,
                "apiKey": "some-key",
                "useSsl": false,
                "activeProfileId": 1,
                "activeProfileName": "HD",
                "activeDirectory": "/media",
                "is4k": false,
                "enableSeasonFolders": true,
                "isDefault": true
            }])))
            .mount(&o_server)
            .await;

        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());

        cleanup_seerr_registration_body(
            &client,
            &app,
            "test",
            &recorder,
            &obj_ref,
            Some(&o_server.uri()),
        )
        .await
        .expect("no matching registered Sonarr server is a no-op success");

        assert!(
            event_post_bodies(&mock_server).await.is_empty(),
            "no-match skip path must not publish any Event"
        );
    }

    /// Successful removal publishes the existing `Normal`/`ProwlarrCleanup` Event and
    /// never a `CleanupFailed` one. Exercised through `_body` with a `base_url_override`
    /// because the in-cluster Prowlarr URL cannot resolve in tests.
    #[tokio::test]
    async fn cleanup_prowlarr_registration_success_publishes_normal_event() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;

        let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        let port = servarr_crds::AppDefaults::try_for_app(&AppType::Sonarr)
            .expect("Sonarr defaults")
            .service
            .ports[0]
            .port;
        let app_url = format!("http://{}.test.svc:{port}", app.name_any());

        mount_servarrapps_list(
            &mock_server,
            json!([prowlarr_app_json("my-prowlarr", Some("prowlarr-secret"))]),
        )
        .await;
        mount_secret_mock(
            &mock_server,
            "test",
            "prowlarr-secret",
            json!({ "api-key": "dGVzdC1rZXk=" }),
        )
        .await;

        let p_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/applications"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                { "id": 1, "name": "sonarr", "fields": [{ "name": "baseUrl", "value": app_url }] }
            ])))
            .mount(&p_server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/api/v1/applications/1"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&p_server)
            .await;

        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());

        cleanup_prowlarr_registration_body(
            &client,
            &app,
            "test",
            &recorder,
            &obj_ref,
            Some(&p_server.uri()),
        )
        .await
        .expect("a matching registered application is removed");

        let events = event_post_bodies(&mock_server).await;
        assert_eq!(
            events.len(),
            1,
            "exactly one Normal Event on success: {events:?}"
        );
        assert_eq!(events[0]["type"], "Normal");
        assert_eq!(events[0]["reason"], "ProwlarrCleanup");
    }

    /// Successful removal publishes the existing `Normal`/`SeerrCleanup` Event and
    /// never a `CleanupFailed` one. Exercised through `_body` with a `base_url_override`.
    #[tokio::test]
    async fn cleanup_seerr_registration_success_publishes_normal_event() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;

        let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        let port = servarr_crds::AppDefaults::try_for_app(&AppType::Sonarr)
            .expect("Sonarr defaults")
            .service
            .ports[0]
            .port;
        let app_hostname = format!("{}.test.svc", app.name_any());

        mount_servarrapps_list(
            &mock_server,
            json!([seerr_app_json("my-seerr", Some("seerr-secret"))]),
        )
        .await;
        mount_secret_mock(
            &mock_server,
            "test",
            "seerr-secret",
            json!({ "api-key": "dGVzdC1rZXk=" }),
        )
        .await;

        let o_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/settings/sonarr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
                "id": 1,
                "name": "Sonarr",
                "hostname": app_hostname,
                "port": port,
                "apiKey": "some-key",
                "useSsl": false,
                "activeProfileId": 1,
                "activeProfileName": "HD",
                "activeDirectory": "/media",
                "is4k": false,
                "enableSeasonFolders": true,
                "isDefault": true
            }])))
            .mount(&o_server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/settings/sonarr/1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": 1,
                "name": "Sonarr",
                "hostname": app_hostname,
                "port": port,
                "apiKey": "some-key",
                "useSsl": false,
                "activeProfileId": 1,
                "activeProfileName": "HD",
                "activeDirectory": "/media",
                "is4k": false,
                "enableSeasonFolders": true,
                "isDefault": true
            })))
            .expect(1)
            .mount(&o_server)
            .await;

        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());

        cleanup_seerr_registration_body(
            &client,
            &app,
            "test",
            &recorder,
            &obj_ref,
            Some(&o_server.uri()),
        )
        .await
        .expect("a matching registered Sonarr server is removed");

        let events = event_post_bodies(&mock_server).await;
        assert_eq!(
            events.len(),
            1,
            "exactly one Normal Event on success: {events:?}"
        );
        assert_eq!(events[0]["type"], "Normal");
        assert_eq!(events[0]["reason"], "SeerrCleanup");
    }

    // ---- CleanupSeverity classification tests (#451) ----

    fn api_status_error(code: u16) -> kube::Error {
        kube::Error::Api(Box::new(kube::core::Status {
            code,
            ..Default::default()
        }))
    }

    #[test]
    fn kube_error_cleanup_severity_by_status_code() {
        for (code, expected) in [
            (404, CleanupSeverity::Terminal),
            (400, CleanupSeverity::Transient),
            (403, CleanupSeverity::Transient),
            (409, CleanupSeverity::Transient),
            (500, CleanupSeverity::Transient),
            (503, CleanupSeverity::Transient),
        ] {
            assert_eq!(
                api_status_error(code).cleanup_severity(),
                expected,
                "status {code} should be {expected:?}"
            );
        }
    }

    #[test]
    fn secret_error_kube_cleanup_severity_by_status_code() {
        for (code, expected) in [
            (404, CleanupSeverity::Terminal),
            (403, CleanupSeverity::Transient),
        ] {
            let err = servarr_api::SecretError::Kube(api_status_error(code));
            assert_eq!(
                err.cleanup_severity(),
                expected,
                "status {code} should be {expected:?}"
            );
        }
    }

    #[test]
    fn secret_error_malformed_secret_is_transient() {
        // The Secret exists but is missing data/the key, or the value isn't UTF-8 — that's a
        // config problem, not proof the downstream state is absent, so it must keep retrying.
        let errs = [
            servarr_api::SecretError::NoData { name: "s".into() },
            servarr_api::SecretError::KeyNotFound {
                name: "s".into(),
                key: "k".into(),
            },
            servarr_api::SecretError::InvalidUtf8 {
                name: "s".into(),
                key: "k".into(),
            },
        ];
        for err in errs {
            assert_eq!(
                err.cleanup_severity(),
                CleanupSeverity::Transient,
                "{err:?} should be transient"
            );
        }
    }

    #[test]
    fn api_error_cleanup_severity_by_status_code() {
        for (status, expected) in [
            (404, CleanupSeverity::Terminal),
            (400, CleanupSeverity::Transient),
            (401, CleanupSeverity::Transient),
            (403, CleanupSeverity::Transient),
            (500, CleanupSeverity::Transient),
            (503, CleanupSeverity::Transient),
        ] {
            let err = servarr_api::ApiError::ApiResponse {
                status,
                body: String::new(),
            };
            assert_eq!(
                err.cleanup_severity(),
                expected,
                "status {status} should be {expected:?}"
            );
        }
    }

    // ---- RetryOutlook classification tests (#669) ----

    #[test]
    fn kube_error_retry_outlook_by_status_code() {
        for (code, expected) in [
            // Any 4xx except 429 means the request itself is rejected -- deterministic given
            // the same input, so it needs a manual fix rather than a passive retry.
            (400, RetryOutlook::NeedsManualFix),
            (401, RetryOutlook::NeedsManualFix),
            (403, RetryOutlook::NeedsManualFix),
            (409, RetryOutlook::NeedsManualFix),
            // 429 (rate limit) and 5xx are the genuinely retry-friendly cases.
            (429, RetryOutlook::MaySelfResolve),
            (500, RetryOutlook::MaySelfResolve),
            (503, RetryOutlook::MaySelfResolve),
        ] {
            assert_eq!(
                api_status_error(code).retry_outlook(),
                expected,
                "status {code} should be {expected:?}"
            );
        }
    }

    #[test]
    fn kube_error_retry_outlook_needs_manual_fix_for_deterministic_client_variants() {
        // #669 review (silent-failure-hunter): a match-arm-level catch-all would silently
        // default any new/rare kube::Error variant to MaySelfResolve, exactly the failure mode
        // this trait's doc comment says not to allow. Exhaustive match instead -- this test
        // spot-checks a sample of the deterministic-config variants land on NeedsManualFix.
        assert_eq!(
            kube::Error::TlsRequired.retry_outlook(),
            RetryOutlook::NeedsManualFix
        );
        assert_eq!(
            kube::Error::LinesCodecMaxLineLengthExceeded.retry_outlook(),
            RetryOutlook::NeedsManualFix
        );
    }

    #[test]
    fn kube_error_retry_outlook_may_self_resolve_for_transport_variants() {
        assert_eq!(
            kube::Error::ReadEvents(std::io::Error::other("boom")).retry_outlook(),
            RetryOutlook::MaySelfResolve
        );
    }

    #[test]
    fn secret_error_kube_retry_outlook_by_status_code() {
        for (code, expected) in [
            (403, RetryOutlook::NeedsManualFix),
            (500, RetryOutlook::MaySelfResolve),
        ] {
            let err = servarr_api::SecretError::Kube(api_status_error(code));
            assert_eq!(
                err.retry_outlook(),
                expected,
                "status {code} should be {expected:?}"
            );
        }
    }

    #[test]
    fn secret_error_malformed_secret_needs_manual_fix() {
        // A missing key or non-UTF8 value needs a human to fix the Secret's contents -- it
        // will never clear on its own, unlike the cleanup_severity classification (which keeps
        // it Transient so the finalizer isn't dropped while the fix is pending).
        let errs = [
            servarr_api::SecretError::NoData { name: "s".into() },
            servarr_api::SecretError::KeyNotFound {
                name: "s".into(),
                key: "k".into(),
            },
            servarr_api::SecretError::InvalidUtf8 {
                name: "s".into(),
                key: "k".into(),
            },
        ];
        for err in errs {
            assert_eq!(
                err.retry_outlook(),
                RetryOutlook::NeedsManualFix,
                "{err:?} should need a manual fix"
            );
        }
    }

    #[test]
    fn api_error_retry_outlook_by_variant() {
        assert_eq!(
            servarr_api::ApiError::ApiResponse {
                status: 401,
                body: String::new(),
            }
            .retry_outlook(),
            RetryOutlook::NeedsManualFix,
            "401 from the downstream *arr app"
        );
        assert_eq!(
            servarr_api::ApiError::ApiResponse {
                status: 403,
                body: String::new(),
            }
            .retry_outlook(),
            RetryOutlook::NeedsManualFix,
            "403 from the downstream *arr app"
        );
        assert_eq!(
            servarr_api::ApiError::ApiResponse {
                status: 400,
                body: String::new(),
            }
            .retry_outlook(),
            RetryOutlook::NeedsManualFix,
            "400 (malformed request) from the downstream *arr app"
        );
        assert_eq!(
            servarr_api::ApiError::ApiResponse {
                status: 429,
                body: String::new(),
            }
            .retry_outlook(),
            RetryOutlook::MaySelfResolve,
            "429 (rate limit) is genuinely retry-friendly"
        );
        assert_eq!(
            servarr_api::ApiError::ApiResponse {
                status: 500,
                body: String::new(),
            }
            .retry_outlook(),
            RetryOutlook::MaySelfResolve,
            "500 from the downstream *arr app"
        );
        assert_eq!(
            servarr_api::ApiError::InvalidApiKey.retry_outlook(),
            RetryOutlook::NeedsManualFix
        );
        assert_eq!(
            servarr_api::ApiError::OperationFailed {
                message: "nope".into()
            }
            .retry_outlook(),
            RetryOutlook::MaySelfResolve,
            "free-text rejection can't be reliably classified further"
        );
    }

    // ---- CleanupSeverity::Terminal wrapper behavior tests (#451) ----

    /// A 404 on the `api_key_secret` Secret GET (deleted out-of-band) is terminal for either
    /// cleanup path: the wrapper must treat it as idempotent success — `Ok(())`, no
    /// `CleanupFailed` Event — instead of a retryable failure. Generates one test per
    /// (cleanup fn, app-json builder, app name, secret name) tuple; the two invocations below
    /// differ only in those four identifiers.
    macro_rules! secret_not_found_is_terminal_no_event_test {
        ($test_name:ident, $cleanup_fn:ident, $app_json_fn:ident, $app_name:literal, $secret_name:literal) => {
            #[tokio::test]
            async fn $test_name() {
                let mock_server = MockServer::start().await;
                let client = build_mock_client(&mock_server.uri()).await;
                mount_event_post_mock(&mock_server).await;
                mount_servarrapps_list(
                    &mock_server,
                    json!([$app_json_fn($app_name, Some($secret_name))]),
                )
                .await;
                mount_kube_status_error(
                    &mock_server,
                    concat!("/api/v1/namespaces/test/secrets/", $secret_name),
                    404,
                    "unused-seed",
                )
                .await;

                let recorder = Recorder::new(client.clone(), "test".into());
                let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
                let obj_ref = app.object_ref(&());

                $cleanup_fn(&client, &app, "test", &recorder, &obj_ref, None)
                    .await
                    .expect("a secret deleted out-of-band is terminal, not a failure");

                assert!(
                    event_post_bodies(&mock_server).await.is_empty(),
                    "terminal cleanup must not publish a CleanupFailed Event"
                );
            }
        };
    }

    secret_not_found_is_terminal_no_event_test!(
        cleanup_prowlarr_registration_secret_not_found_is_terminal_no_event,
        cleanup_prowlarr_registration,
        prowlarr_app_json,
        "my-prowlarr",
        "prowlarr-secret"
    );
    secret_not_found_is_terminal_no_event_test!(
        cleanup_seerr_registration_secret_not_found_is_terminal_no_event,
        cleanup_seerr_registration,
        seerr_app_json,
        "my-seerr",
        "seerr-secret"
    );

    // ---- CleanupSeverity::Transient LIST-endpoint tests (#451 review follow-up) ----
    //
    // A 404 on a GET-by-name/DELETE-by-id call proves the specific target is gone (terminal).
    // A 404 on a LIST/collection call means the *endpoint* wasn't found (CRD not yet served,
    // misconfigured urlBase, wrong route) — a real, retryable problem, not proof the cleanup
    // target is absent. `cleanup_map_err_transient` must be used at every LIST call site so this
    // never folds into the terminal/idempotent-success path.

    /// A 404 from the ServarrApps LIST call itself (used to find the sync-enabled Prowlarr
    /// instance) must stay Transient: publish `CleanupFailed` and return `Err`, not silently
    /// succeed.
    #[tokio::test]
    async fn cleanup_prowlarr_registration_servarrapps_list_404_is_transient_not_terminal() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;
        mount_kube_status_error(
            &mock_server,
            "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            404,
            "unused-seed",
        )
        .await;

        let recorder = Recorder::new(client.clone(), "test".into());
        let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        let obj_ref = app.object_ref(&());

        cleanup_prowlarr_registration(&client, &app, "test", &recorder, &obj_ref, None)
            .await
            .expect_err("a 404 on a LIST call is transient, not proof the target is gone");

        let events = event_post_bodies(&mock_server).await;
        assert_eq!(
            events.len(),
            1,
            "a transient LIST failure must still publish CleanupFailed: {events:?}"
        );
        assert_eq!(events[0]["reason"], "CleanupFailed");
    }

    /// A 404 from Prowlarr's own `list_applications` call must stay Transient for the same
    /// reason — it's a collection endpoint, not a lookup of a specific registration.
    #[tokio::test]
    async fn cleanup_prowlarr_registration_list_applications_404_is_transient_not_terminal() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;

        let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        mount_servarrapps_list(
            &mock_server,
            json!([prowlarr_app_json("my-prowlarr", Some("prowlarr-secret"))]),
        )
        .await;
        mount_secret_mock(
            &mock_server,
            "test",
            "prowlarr-secret",
            json!({ "api-key": "dGVzdC1rZXk=" }),
        )
        .await;

        let p_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/applications"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({
                "message": "not found"
            })))
            .mount(&p_server)
            .await;

        let recorder = Recorder::new(client.clone(), "test".into());
        let obj_ref = app.object_ref(&());

        let err = cleanup_prowlarr_registration_body(
            &client,
            &app,
            "test",
            &recorder,
            &obj_ref,
            Some(&p_server.uri()),
        )
        .await
        .expect_err("a 404 on Prowlarr's applications LIST is transient, not proof of absence");

        assert_eq!(
            err.severity,
            CleanupSeverity::Transient,
            "LIST-endpoint 404 must not classify as Terminal"
        );
    }

    /// The same LIST-vs-lookup distinction applies to Seerr's `list_sonarr`/`list_radarr`.
    #[tokio::test]
    async fn seerr_remove_server_list_404_is_transient_not_terminal() {
        let o_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/settings/sonarr"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({
                "message": "not found"
            })))
            .mount(&o_server)
            .await;

        let seerr_client = servarr_api::SeerrClient::new(&o_server.uri(), "test-key");
        let app = make_test_app("my-sonarr", "test", AppType::Sonarr);

        let err = seerr_remove_server(&seerr_client, &app, "my-sonarr.test.svc", 8989, SonarrSeerr)
            .await
            .expect_err("a 404 on Seerr's Sonarr-servers LIST is transient, not proof of absence");

        assert_eq!(
            err.severity,
            CleanupSeverity::Transient,
            "LIST-endpoint 404 must not classify as Terminal"
        );
    }

    // ---- reconcile() finalizer-retry behavior tests (#451) ----
    //
    // Before #451, `reconcile()` unconditionally stripped both finalizers after a deleting app's
    // cleanup attempts, regardless of whether either cleanup actually succeeded — a transient
    // failure (e.g. a listing call returning 500) silently orphaned the downstream registration
    // instead of ever being retried. These tests exercise `reconcile()` itself (not just the
    // cleanup wrapper) to prove the finalizer is now retained, and an error returned so
    // `error_policy` requeues, when cleanup is merely transient — and that it's still dropped
    // when cleanup proves the downstream target is already gone.

    /// Build a deleting Sonarr `ServarrApp` carrying both cleanup finalizers.
    fn make_deleting_app_with_finalizers(name: &str, ns: &str) -> ServarrApp {
        let mut app = make_test_app(name, ns, AppType::Sonarr);
        app.metadata.deletion_timestamp =
            Some(k8s_openapi::apimachinery::pkg::apis::meta::v1::Time(
                k8s_openapi::jiff::Timestamp::now(),
            ));
        app.metadata.finalizers = Some(vec![
            PROWLARR_FINALIZER.to_string(),
            SEERR_FINALIZER.to_string(),
        ]);
        app
    }

    /// Capture the JSON bodies of PATCH requests to the ServarrApp's own (non-status) endpoint,
    /// i.e. the finalizer-removal patch `reconcile()` issues.
    async fn servarrapp_patch_bodies(
        mock_server: &MockServer,
        name: &str,
    ) -> Vec<serde_json::Value> {
        let mut bodies = Vec::new();
        let expected_path =
            format!("/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps/{name}");
        for req in mock_server.received_requests().await.unwrap_or_default() {
            if req.method == wiremock::http::Method::PATCH
                && req.url.path() == expected_path
                && let Ok(body) = serde_json::from_slice::<serde_json::Value>(&req.body)
            {
                bodies.push(body);
            }
        }
        bodies
    }

    async fn mount_servarrapp_finalizer_patch_mock(mock_server: &MockServer, name: &str) {
        Mock::given(method("PATCH"))
            .and(path(format!(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps/{name}"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "ServarrApp",
                "metadata": {
                    "name": name,
                    "namespace": "test",
                    "uid": "test-uid-12345",
                    "resourceVersion": "2"
                },
                "spec": { "app": "Sonarr" }
            })))
            .mount(mock_server)
            .await;
    }

    /// A transient cleanup failure (a 500 from the ServarrApps list call, hit by both the
    /// Prowlarr and Seerr cleanup paths) must keep both finalizers and return an error, so
    /// `error_policy` requeues instead of the app being silently unstuck with the registrations
    /// never actually cleaned up.
    #[tokio::test]
    async fn reconcile_keeps_finalizers_and_errors_on_transient_cleanup_failure() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;
        mount_kube_status_error(
            &mock_server,
            "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
            500,
            "unused-seed",
        )
        .await;
        mount_servarrapp_finalizer_patch_mock(&mock_server, "my-sonarr").await;

        let app = make_deleting_app_with_finalizers("my-sonarr", "test");
        let ctx = Arc::new(
            Context::new(client.clone()).expect("test env has a readable WATCH_NAMESPACE"),
        );

        let result = reconcile(Arc::new(app), ctx).await;

        assert!(
            matches!(result, Err(Error::CleanupPending)),
            "a transient cleanup failure must surface Error::CleanupPending so error_policy \
             requeues, got: {result:?}"
        );

        // Both cleanups failed, so the computed finalizer list is identical to the existing one
        // — no patch is issued at all (a no-op PATCH would just churn the API server every
        // requeue for a stuck app). The finalizers are retained simply because nothing removed
        // them from the object in the first place.
        let patches = servarrapp_patch_bodies(&mock_server, "my-sonarr").await;
        assert!(
            patches.is_empty(),
            "an unchanged finalizer list must not trigger a no-op patch: {patches:?}"
        );
    }

    /// When only one cleanup target is provably gone, only that finalizer must be dropped — the
    /// other, still-pending finalizer must survive and `reconcile()` must still return
    /// `Error::CleanupPending` for it.
    #[tokio::test]
    async fn reconcile_drops_only_the_finalizer_whose_cleanup_succeeded() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;
        // Both cleanup bodies share one ServarrApps LIST call. Only an Seerr instance is
        // present, so the Prowlarr cleanup finds nothing to do and succeeds trivially, while the
        // Seerr cleanup finds its target and then fails transiently reading its secret
        // (403, not 404 — a real, retryable failure, not proof the registration is gone).
        mount_servarrapps_list(
            &mock_server,
            json!([seerr_app_json("my-seerr", Some("seerr-secret"))]),
        )
        .await;
        mount_kube_status_error(
            &mock_server,
            "/api/v1/namespaces/test/secrets/seerr-secret",
            403,
            "unused-seed",
        )
        .await;
        mount_servarrapp_finalizer_patch_mock(&mock_server, "my-sonarr").await;

        let app = make_deleting_app_with_finalizers("my-sonarr", "test");
        let ctx = Arc::new(
            Context::new(client.clone()).expect("test env has a readable WATCH_NAMESPACE"),
        );
        let result = reconcile(Arc::new(app), ctx).await;

        assert!(
            matches!(result, Err(Error::CleanupPending)),
            "the Seerr finalizer is still pending, so error_policy must requeue: {result:?}"
        );

        let patches = servarrapp_patch_bodies(&mock_server, "my-sonarr").await;
        assert_eq!(patches.len(), 1, "exactly one finalizer patch: {patches:?}");
        let finalizers = patches[0]["metadata"]["finalizers"]
            .as_array()
            .expect("finalizers is an array")
            .iter()
            .map(|v| v.as_str().unwrap_or_default())
            .collect::<Vec<_>>();
        assert_eq!(
            finalizers,
            vec![SEERR_FINALIZER],
            "the succeeded Prowlarr finalizer must be dropped and the still-pending Seerr \
             finalizer must survive: {finalizers:?}"
        );
    }

    /// When the cleanup target is provably gone (secret deleted out-of-band, 404), both
    /// finalizers must be dropped and `reconcile()` must succeed — no indefinite retry over a
    /// target that can never come back.
    #[tokio::test]
    async fn reconcile_removes_finalizers_and_succeeds_when_cleanup_target_already_gone() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        mount_event_post_mock(&mock_server).await;
        mount_servarrapps_list(
            &mock_server,
            json!([
                prowlarr_app_json("my-prowlarr", Some("shared-secret")),
                seerr_app_json("my-seerr", Some("shared-secret")),
            ]),
        )
        .await;
        mount_kube_status_error(
            &mock_server,
            "/api/v1/namespaces/test/secrets/shared-secret",
            404,
            "unused-seed",
        )
        .await;
        mount_servarrapp_finalizer_patch_mock(&mock_server, "my-sonarr").await;

        let app = make_deleting_app_with_finalizers("my-sonarr", "test");
        let ctx = Arc::new(
            Context::new(client.clone()).expect("test env has a readable WATCH_NAMESPACE"),
        );

        let result = reconcile(Arc::new(app), ctx).await;

        assert!(
            result.is_ok(),
            "both cleanup targets already gone must be treated as complete: {result:?}"
        );
        assert!(
            event_post_bodies(&mock_server).await.is_empty(),
            "terminal cleanup must not publish any CleanupFailed Event"
        );

        let patches = servarrapp_patch_bodies(&mock_server, "my-sonarr").await;
        assert_eq!(patches.len(), 1, "exactly one finalizer patch: {patches:?}");
        let finalizers = patches[0]["metadata"]["finalizers"]
            .as_array()
            .expect("finalizers is an array");
        assert!(
            finalizers.is_empty(),
            "both finalizers must be dropped once their targets are provably gone: {finalizers:?}"
        );
    }
}
