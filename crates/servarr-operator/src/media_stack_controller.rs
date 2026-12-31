use chrono;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use anyhow::Result;
use futures::StreamExt;
use k8s_openapi::api::core::v1::PersistentVolumeClaim;
use kube::api::{Api, ListParams, ObjectList, Patch, PatchParams};
use kube::runtime::controller::{Action, Controller};
use kube::runtime::watcher;
use kube::{Client, Resource, ResourceExt};
use servarr_api::TenantSafeMessage;
use servarr_api::k8s::kube_err_summary;
use servarr_crds::{
    AppType, Condition, MediaStack, MediaStackStatus, ServarrApp, ServarrAppSpec, StackAppStatus,
    StackPhase,
};
use thiserror::Error;
use tokio::time::Duration;
use tracing::{debug, error, info, warn};

use crate::context::Context;
use crate::metrics::{
    increment_managed_stacks_list_failure, increment_stack_reconcile_total,
    observe_stack_reconcile_duration, set_managed_stacks,
};
use crate::stack_rejects;

mod expand;
mod nfs_server;
mod rollout;
mod status;
use nfs_server::reconcile_nfs_server;
use status::{patch_status, report_invalid};

const FIELD_MANAGER: &str = "servarr-operator-stack";
const TIER_TIMEOUT_SECS: i64 = 300; // 5 minutes

#[derive(Debug, Error)]
pub enum Error {
    /// Message is already log-safe: [`kube_err_summary`] strips raw API server response content
    /// before this variant's `Display` ever renders it, so no separate sanitizer method is
    /// needed for logging.
    #[error("Kubernetes API error: {}", kube_err_summary(.0))]
    Kube(#[source] kube::Error),
    /// A failed apply names its object, so the log says which one to look at.
    #[error("cannot apply {what}: {}", kube_err_summary(.source))]
    Apply {
        what: String,
        #[source]
        source: Box<kube::Error>,
    },
    #[error("cannot delete {what}: {}", kube_err_summary(.source))]
    Delete {
        what: String,
        #[source]
        source: Box<kube::Error>,
    },
    #[error("Serialization error: {0}")]
    Serialization(#[source] serde_json::Error),
    #[error("Internal error: {0}")]
    Internal(&'static str),
}

pub fn print_crd() -> Result<()> {
    let crd = servarr_crds::crd_with_legacy_field_aliases::<MediaStack>();
    let yaml = serde_yaml::to_string(&crd)?;
    println!("{yaml}");
    Ok(())
}

/// # Shutdown
///
/// The caller must call [`Context::drain_event_publish_tasks`] on this same `ctx` after this
/// function returns, and must not reuse `ctx` afterward -- this function does not drain
/// `ctx.event_publish_tasks` itself (#755).
pub async fn run(server_state: crate::server::ServerState, ctx: Arc<Context>) -> Result<()> {
    let (stacks, apps) = if let Some(ref ns) = ctx.watch_namespace {
        (
            Api::<MediaStack>::namespaced(ctx.client.clone(), ns),
            Api::<ServarrApp>::namespaced(ctx.client.clone(), ns),
        )
    } else {
        (
            Api::<MediaStack>::all(ctx.client.clone()),
            Api::<ServarrApp>::all(ctx.client.clone()),
        )
    };

    info!("Starting media-stack controller");
    server_state.set_ready();

    Controller::new(stacks, watcher::Config::default())
        .owns(apps, watcher::Config::default())
        .shutdown_on_signal()
        .run(reconcile, error_policy, ctx)
        .for_each(|res| async move {
            match res {
                Ok(o) => info!(?o, "media-stack reconciled"),
                Err(e) => error!(%e, "media-stack reconcile error"),
            }
        })
        .await;

    Ok(())
}

pub async fn reconcile(stack: Arc<MediaStack>, ctx: Arc<Context>) -> Result<Action, Error> {
    let client = &ctx.client;
    let name = stack.name_any();
    let ns = stack.namespace().unwrap_or_else(|| "default".into());
    let pp = PatchParams::apply(FIELD_MANAGER).force();

    info!(%name, %ns, "reconciling MediaStack");
    let start_time = std::time::Instant::now();

    // Each refusal must come before the first write, which is the NFS server.
    let checked = expand::check_nfs(&stack.spec).and_then(|()| {
        expand::expand_apps(&stack.spec, &name, &ns, stack.spec.nfs.as_ref()).map(|_| ())
    });
    if let Err(refusal) = checked {
        return report_invalid(&stack, client, refusal).await;
    }

    // Reconcile in-cluster NFS server StatefulSet and Service.
    // Returns the pod IP if the server is running (used below to bypass cluster DNS).
    // A refused delete of the server is returned after the apps and the status are done.
    let (nfs_pod_ip, nfs_delete_failure) =
        match reconcile_nfs_server(&stack, client, &name, &ns, &pp).await {
            Ok(ip) => (ip, None),
            Err(e @ Error::Delete { .. }) => (None, Some(e)),
            Err(e) => return Err(e),
        };

    // Build an effective NfsServerSpec: for in-cluster servers override the server
    // address with the pod IP so the kubelet can resolve it without cluster DNS.
    let nfs_override: Option<servarr_crds::NfsServerSpec>;
    let effective_nfs = match (stack.spec.nfs.as_ref(), nfs_pod_ip) {
        (Some(nfs), Some(ip)) if nfs.external_server.is_none() => {
            nfs_override = Some(servarr_crds::NfsServerSpec {
                external_server: Some(ip),
                external_path: String::new(),
                ..nfs.clone()
            });
            nfs_override.as_ref()
        }
        _ => stack.spec.nfs.as_ref(),
    };

    let expanded = match expand::expand_apps(&stack.spec, &name, &ns, effective_nfs) {
        Ok(expanded) => expanded,
        Err(refusal) => return report_invalid(&stack, client, refusal).await,
    };

    // Group by tier
    let mut tiers = rollout::Tiers::new();
    for (child_name, spec, app_type, tier) in expanded {
        tiers
            .entry(tier)
            .or_default()
            .push((child_name, spec, app_type));
    }

    // Desired child names for orphan cleanup
    let desired_children: HashSet<String> = tiers
        .values()
        .flat_map(|apps| apps.iter().map(|(n, _, _)| n.clone()))
        .collect();

    let sa_api = Api::<ServarrApp>::namespaced(client.clone(), &ns);

    // Cleanup orphaned children BEFORE applying desired children. A renamed app (e.g.
    // Overseerr -> Seerr) produces a new child name whose normalized `spec.app` collides
    // with the stale orphan's under the admission webhook's duplicate-instance check.
    // Deleting the orphan first avoids that collision; deleting it after the apply loop
    // (as this used to) means every apply is rejected and cleanup is never reached,
    // permanently wedging the stack (#533).
    let label_selector = format!("servarr.dev/stack={name}");
    let existing = sa_api
        .list(&ListParams::default().labels(&label_selector))
        .await
        .map_err(Error::Kube)?;

    let pvc_api = Api::<PersistentVolumeClaim>::namespaced(client.clone(), &ns);
    let stuck_orphans =
        cleanup_orphaned_children(&sa_api, &pvc_api, &stack, &desired_children, &existing).await;

    let rollout = rollout::roll_out(&stack, &sa_api, &pp, &tiers).await?;

    let total_apps = desired_children.len() as i32;
    let status = status::rolled_out(&stack, rollout, total_apps, &stuck_orphans);
    patch_status(client, &ns, &name, &status).await?;
    if let Some(e) = nfs_delete_failure {
        return Err(e);
    }

    // Update managed-stacks gauge
    let gauge_api = if let Some(ref ns) = ctx.watch_namespace {
        Api::<MediaStack>::namespaced(client.clone(), ns)
    } else {
        Api::<MediaStack>::all(client.clone())
    };
    update_managed_stacks_gauge(&gauge_api).await;

    let duration = start_time.elapsed().as_secs_f64();
    observe_stack_reconcile_duration(duration);
    increment_stack_reconcile_total("success");

    let phase = status.phase;
    info!(%name, %phase, ready = status.ready_apps, total = total_apps,
        "MediaStack reconciliation complete");

    // Requeue interval based on phase
    let requeue = match phase {
        StackPhase::Ready => Duration::from_secs(300),
        _ => Duration::from_secs(30),
    };

    Ok(Action::requeue(requeue))
}

/// Refresh the `servarr_operator_managed_stacks` gauge from a fresh list of MediaStacks.
///
/// A failed list is not silently dropped: it warns and increments
/// `servarr_operator_managed_stacks_list_failures_total`, so a persistent failure shows up in
/// metrics instead of leaving the gauge frozen at its last good value with nothing to say it
/// stopped updating (same pattern as the ServarrApp managed-apps gauge, #751).
async fn update_managed_stacks_gauge(gauge_api: &Api<MediaStack>) {
    match gauge_api.list(&ListParams::default()).await {
        Ok(stack_list) => {
            let mut counts: std::collections::HashMap<String, i64> =
                std::collections::HashMap::new();
            for s in &stack_list.items {
                let key = s.namespace().unwrap_or_default();
                *counts.entry(key).or_default() += 1;
            }
            for (ns_key, count) in &counts {
                set_managed_stacks(ns_key, *count);
            }
        }
        Err(e) => {
            warn!(
                error = %kube_err_summary(&e),
                "failed to list MediaStacks for managed-stacks gauge; gauge value is now stale"
            );
            increment_managed_stacks_list_failure();
        }
    }
}

/// Whether `e` proves the target the caller just tried to patch/delete is already gone, so the
/// caller can drop it silently instead of warning.
///
/// Deliberately does **not** adopt `controller::cleanup::ClassifyCleanupSeverity` (see #659):
/// that trait's Terminal/Transient duality exists to decide whether a finalizer keeps the CR
/// around for a retry, with a Warning Event published on the Transient path. Every call site
/// here is a best-effort orphan-cleanup step during normal reconciliation (detach a PVC owner
/// ref, delete an orphaned child/NFS resource) — there's no finalizer, no retry decision to
/// make, and no Event to publish; a non-404 error just gets logged and reconciliation moves on.
/// Sharing the underlying 404 check (not the retry semantics built on it) is enough — see
/// `servarr_api::k8s::is_kube_not_found`.
fn is_not_found(e: &kube::Error) -> bool {
    servarr_api::k8s::is_kube_not_found(e)
}

/// Whether `stack` owns `child`, as it owns each app that it creates.
fn owned_by_stack(child: &ServarrApp, stack: &MediaStack) -> bool {
    let uid = stack.metadata.uid.as_ref();
    child
        .owner_references()
        .iter()
        .any(|r| r.kind == "MediaStack" && Some(&r.uid) == uid)
}

/// Whether `pvc`'s ownerReferences include `child_uid`. Used by the #719 fallback lookup to
/// scope a namespace-wide PVC list down to only what this specific child actually owns --
/// stricter than a label match, which a third-party PVC (e.g. from Helm) could satisfy without
/// being owned by this child.
fn pvc_owned_by(pvc: &PersistentVolumeClaim, child_uid: Option<&str>) -> bool {
    let Some(uid) = child_uid else {
        return false;
    };
    pvc.metadata
        .owner_references
        .as_ref()
        .is_some_and(|refs| refs.iter().any(|r| r.uid == uid))
}

fn is_invalid(e: &kube::Error) -> bool {
    matches!(e, kube::Error::Api(response) if response.code == 422)
}

async fn still_owned(
    pvc_api: &Api<PersistentVolumeClaim>,
    pvc_name: &str,
    uid: &str,
) -> Result<bool, kube::Error> {
    let pvc = pvc_api.get_opt(pvc_name).await?;
    Ok(pvc.is_some_and(|pvc| pvc_owned_by(&pvc, Some(uid))))
}

/// Detaches the ownerReference from each named PVC, returning the most severe failure
/// encountered (if any). A 404 is treated as "already detached", not a failure (#670).
async fn detach_pvc_owner_refs<'a>(
    pvc_api: &Api<PersistentVolumeClaim>,
    name: &str,
    child_name: &str,
    child_uid: Option<&str>,
    pvc_names: impl Iterator<Item = &'a str>,
) -> Option<DetachFailureCause> {
    // With no UID the detach matches no owner, and the child delete then takes its PVCs.
    let Some(uid) = child_uid else {
        warn!(%name, child = %child_name, "cannot detach PVCs: the child has no UID");
        return Some(DetachFailureCause::Transient);
    };
    let mut detach_failure: Option<DetachFailureCause> = None;
    for pvc_name in pvc_names {
        // `ownerReferences` merges by UID, so the other owners of the PVC stay.
        let detach = serde_json::json!({ "metadata": { "ownerReferences": [
            { "$patch": "delete", "uid": uid }
        ] } });
        let patched = pvc_api
            .patch(pvc_name, &PatchParams::default(), &Patch::Strategic(detach))
            .await;
        let error = match patched {
            Ok(_) => continue,
            // The API server answers 422 when the PVC has no owner reference to delete.
            Err(e) if is_invalid(&e) => match still_owned(pvc_api, pvc_name, uid).await {
                Ok(false) => {
                    debug!(
                        %name, child = %child_name, pvc = %pvc_name,
                        "PVC is gone or has no such owner"
                    );
                    continue;
                }
                Ok(true) => e,
                Err(read_error) => {
                    warn!(
                        %name, pvc = %pvc_name, error = %kube_err_summary(&e),
                        "cannot read the PVC after a refused detach"
                    );
                    read_error
                }
            },
            Err(e) if is_not_found(&e) => {
                // #670: a 404 here is ambiguous by construction -- it could mean the PVC was
                // already detached (a prior reconcile's patch already succeeded, or the PVC was
                // deleted out-of-band), or it could mean the computed PVC name never matched
                // any real PVC (a naming-convention drift between it and the PVC's actual
                // creation path). Neither blocks cleanup today, but this line gives on-call a
                // breadcrumb: a PVC name that should exist showing up here repeatedly is a
                // signal to check `servarr_resources::pvc`/`common::child_name` for drift.
                debug!(
                    %name, child = %child_name, pvc = %pvc_name,
                    "PVC ownerReference detach returned 404 -- already detached/deleted, or the \
                     computed PVC name never matched a real PVC"
                );
                continue;
            }
            Err(e) => e,
        };
        let cause = DetachFailureCause::from_kube_error(&error);
        detach_failure = Some(detach_failure.map_or(cause, |prev| prev.most_severe(cause)));
        warn!(
            %name, child = %child_name, pvc = %pvc_name,
            error = %kube_err_summary(&error), cause = cause.as_str(),
            "failed to detach PVC ownership before orphan cleanup"
        );
    }
    detach_failure
}

/// Reads back a child's ready status after applying it. A real API/network failure here is
/// indistinguishable from "still starting up" if silently folded into `false` -- log it so
/// on-call can tell the two apart (#721).
async fn read_child_ready(sa_api: &Api<ServarrApp>, name: &str, child_name: &str) -> bool {
    match sa_api.get(child_name).await {
        Ok(sa) => sa.status.as_ref().is_some_and(|s| s.ready),
        Err(e) => {
            warn!(
                %name, child = %child_name, error = %kube_err_summary(&e),
                "failed to read back child status after apply"
            );
            false
        }
    }
}

/// Why a PVC-detach step failed, for on-call triage (#610): a permission denial needs a manual
/// fix and will never clear on retry, while a transient error (5xx, network) may resolve on its
/// own next reconcile. On-call can't tell these apart from an identical `warn!` +
/// forever-retry line alone.
///
/// A third bucket, `ConfigError` (a `pvc::build_all` config problem such as a
/// `spec.persistence` mount-path collision, #673), existed here until #719 gave the detach a
/// namespace-wide ownerReference-based fallback: that fallback always resolves to either a
/// confirmed-safe outcome or a real `kube::Error` (Forbidden/Transient), so there is no longer a
/// distinct "config is broken, not a retry" case for this step to report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DetachFailureCause {
    /// A `401`/`403` API response, or a `kube::Error::Auth` (credential/exec-plugin) failure.
    Forbidden,
    /// Any other failure (5xx, network).
    Transient,
}

impl DetachFailureCause {
    fn from_kube_error(e: &kube::Error) -> Self {
        // Shared with cleanup.rs's RetryOutlook (#669) via servarr_api::k8s -- see that
        // function's doc comment for why a PVC-detach PATCH only needs this narrower check
        // rather than cleanup.rs's fuller classification.
        if servarr_api::k8s::is_kube_permission_denied(e) {
            Self::Forbidden
        } else {
            Self::Transient
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Forbidden => "permission-denied",
            Self::Transient => "transient",
        }
    }

    /// A child can hit more than one failure cause across its PVCs -- prefer whichever cause is
    /// least likely to self-resolve, since that's the more actionable signal to surface.
    /// `Forbidden` (needs a cluster-admin permission fix) outranks `Transient` (may clear on its
    /// own).
    fn most_severe(self, other: Self) -> Self {
        fn rank(cause: DetachFailureCause) -> u8 {
            match cause {
                DetachFailureCause::Forbidden => 1,
                DetachFailureCause::Transient => 0,
            }
        }
        if rank(self) >= rank(other) {
            self
        } else {
            other
        }
    }
}

/// Names of orphaned children whose PVC detach didn't unambiguously succeed this reconcile,
/// split by whether the failure is expected to self-resolve on retry (#610).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
#[must_use]
struct StuckOrphans {
    /// Blocked on a `401`/`403`/auth failure -- will not self-resolve without a permission fix.
    forbidden: Vec<String>,
    /// Blocked on any other failure -- may self-resolve on retry.
    transient: Vec<String>,
    /// PVC detach succeeded, but the child delete itself failed -- previously only a `warn!`
    /// log line, invisible outside logs (#722).
    delete_failed: Vec<String>,
}

impl StuckOrphans {
    fn is_empty(&self) -> bool {
        self.forbidden.is_empty() && self.transient.is_empty() && self.delete_failed.is_empty()
    }

    fn len(&self) -> usize {
        self.forbidden.len() + self.transient.len() + self.delete_failed.len()
    }
}

/// Deletes `ServarrApp` children no longer present in `desired_children`, first detaching their
/// PVC ownership so cascading GC on the CR delete doesn't take the PVC (and the user's config
/// data) down with it. Returns the children whose PVC detach didn't unambiguously succeed this
/// reconcile -- callers must surface these via status so a stuck orphan is visible via
/// `kubectl describe`/status instead of only a pod log line (#562 follow-up).
///
/// Returns `StuckOrphans`, which is itself `#[must_use]` -- that alone makes discarding this
/// call a warning, so the function isn't separately annotated (clippy's `double_must_use`).
async fn cleanup_orphaned_children(
    sa_api: &Api<ServarrApp>,
    pvc_api: &Api<PersistentVolumeClaim>,
    stack: &MediaStack,
    desired_children: &HashSet<String>,
    existing: &ObjectList<ServarrApp>,
) -> StuckOrphans {
    let stack_name = stack.name_any();
    let name = stack_name.as_str();
    let mut stuck_orphans = StuckOrphans::default();
    for child in existing {
        let child_name = child.name_any();
        if desired_children.contains(&child_name) {
            continue;
        }
        // The label alone is not proof. A user can set it on an app that they made by hand.
        if !owned_by_stack(child, stack) {
            warn!(%name, child = %child_name,
                "keeping a labeled ServarrApp that this MediaStack does not own");
            continue;
        }
        info!(%name, child = %child_name, "deleting orphaned child ServarrApp");
        // Detach this child's PVCs from the ownership chain before deleting the CR.
        // The child's config PVC is owned by it via ownerReference
        // (servarr_resources::common::metadata), and the default cascading delete
        // below would garbage-collect it along with the CR. A renamed app (e.g.
        // Overseerr -> Seerr within a MediaStack) produces a new child name, so this
        // delete now runs -- and succeeds -- on every such rename; it must never
        // silently destroy the user's config data as a side effect of routine
        // cleanup. Everything *else* the child owns (Deployment, Service, Secrets,
        // NetworkPolicy, routes) should still be torn down normally -- a
        // removed/renamed app must actually stop running, not linger unmanaged.
        let detach_failure = match servarr_resources::pvc::build_all(child, None) {
            Ok(plan) => {
                // `claim_names` also holds a protected claim whose creation is refused, so a
                // refused config claim still detaches its ownerReference instead of being
                // garbage-collected with the child (#820).
                let pvc_names: Vec<&str> = plan.claim_names.iter().map(String::as_str).collect();
                detach_pvc_owner_refs(
                    pvc_api,
                    name,
                    &child_name,
                    child.metadata.uid.as_deref(),
                    pvc_names.into_iter(),
                )
                .await
            }
            Err(e) => {
                // Not a `kube::Error` -- `pvc::build_all` has two independent causes (see its
                // doc comment). The `AppType`-defaults-lookup cause is provably unreachable for
                // any real `ServarrApp`; the `resolve_persistence` mount-path-collision cause
                // *is* reachable (#673) and is a config problem, not a transient one -- it needs
                // `spec.persistence` fixed and will not clear on retry.
                //
                // #719: the only reason `build_all` failed is that it can't recompute this
                // child's PVC names from its (broken) spec -- it doesn't mean the PVCs
                // themselves are gone. Fall back to a namespace-wide PVC list filtered by
                // ownerReference UID, so the detach can still run instead of leaving the PVC's
                // ownerReference attached forever. Filtering by ownerReference rather than by
                // the `app.kubernetes.io/instance` label (which Helm and other tools also set
                // to their own release name) means this can never touch a PVC the operator
                // doesn't actually own, and scanning the whole namespace rather than a
                // label-filtered subset means an empty result is a confident "nothing to
                // detach," not "we didn't look hard enough" (security-audit follow-up).
                warn!(
                    %name, child = %child_name, error = %e,
                    "failed to compute child's PVCs before orphan cleanup; falling back to an \
                     ownerReference-based lookup across the namespace"
                );
                let child_uid = child.metadata.uid.as_deref();
                match pvc_api.list(&ListParams::default()).await {
                    Ok(list) => {
                        let pvc_names: Vec<&str> = list
                            .items
                            .iter()
                            .filter(|pvc| pvc_owned_by(pvc, child_uid))
                            .filter_map(|pvc| pvc.metadata.name.as_deref())
                            .collect();
                        detach_pvc_owner_refs(
                            pvc_api,
                            name,
                            &child_name,
                            child_uid,
                            pvc_names.into_iter(),
                        )
                        .await
                    }
                    Err(list_err) => {
                        warn!(
                            %name, child = %child_name, error = %kube_err_summary(&list_err),
                            "namespace-wide PVC lookup also failed; orphan will retry PVC \
                             detach next reconcile"
                        );
                        Some(DetachFailureCause::from_kube_error(&list_err))
                    }
                }
            }
        };
        // Detaching every PVC didn't unambiguously succeed -- deleting the child now
        // would let cascading GC take a still-owned PVC down with it. Leave the child
        // as an orphan; it gets retried on the next reconcile.
        if let Some(cause) = detach_failure {
            warn!(
                %name, child = %child_name, cause = cause.as_str(),
                "skipping orphaned child delete this reconcile; will retry PVC detach next reconcile"
            );
            match cause {
                DetachFailureCause::Forbidden => stuck_orphans.forbidden.push(child_name.clone()),
                DetachFailureCause::Transient => stuck_orphans.transient.push(child_name.clone()),
            }
            continue;
        }
        if let Err(e) = sa_api.delete(&child_name, &Default::default()).await
            && !is_not_found(&e)
        {
            warn!(
                %name,
                child = %child_name,
                error = %kube_err_summary(&e),
                "failed to delete orphaned child"
            );
            stuck_orphans.delete_failed.push(child_name.clone());
        }
    }
    stuck_orphans
}

pub fn error_policy(_stack: Arc<MediaStack>, error: &Error, _ctx: Arc<Context>) -> Action {
    increment_stack_reconcile_total("error");
    warn!(error = %error, "media-stack reconciliation failed, requeuing");
    Action::requeue(Duration::from_secs(60))
}

fn chrono_now() -> String {
    use chrono::{SecondsFormat, Utc};
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use k8s_openapi::apimachinery::pkg::apis::meta::v1::OwnerReference;

    #[test]
    fn print_crd_returns_ok() {
        assert!(print_crd().is_ok());
    }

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
    fn chrono_now_returns_valid_iso8601() {
        let now = chrono_now();
        assert!(now.contains('T'), "should contain T separator: {now}");
        assert!(now.ends_with('Z'), "should end with Z: {now}");
    }

    fn make_kube_api_err(code: u16) -> kube::Error {
        let s = kube::core::Status {
            code,
            ..kube::core::Status::failure("test", "Test")
        };
        kube::Error::Api(Box::new(s))
    }

    #[test]
    fn is_not_found_returns_true_for_404() {
        assert!(is_not_found(&make_kube_api_err(404)));
    }

    #[test]
    fn is_not_found_returns_false_for_403() {
        assert!(!is_not_found(&make_kube_api_err(403)));
    }

    // ---- shared async helpers ----

    async fn build_mock_client(server_uri: &str) -> Client {
        use kube::config::{
            AuthInfo, Cluster, Context as KubeContext, KubeConfigOptions, Kubeconfig,
            NamedAuthInfo, NamedCluster, NamedContext,
        };

        let kubeconfig = Kubeconfig {
            clusters: vec![NamedCluster {
                name: "test".into(),
                cluster: Some(Cluster {
                    server: Some(server_uri.to_string()),
                    insecure_skip_tls_verify: Some(true),
                    ..Default::default()
                }),
                ..Default::default()
            }],
            contexts: vec![NamedContext {
                name: "test".into(),
                context: Some(KubeContext {
                    cluster: "test".into(),
                    user: Some("test".into()),
                    namespace: Some("test".into()),
                    ..Default::default()
                }),
                ..Default::default()
            }],
            auth_infos: vec![NamedAuthInfo {
                name: "test".into(),
                auth_info: Some(AuthInfo::default()),
                ..Default::default()
            }],
            current_context: Some("test".into()),
            ..Default::default()
        };

        let config =
            kube::Config::from_custom_kubeconfig(kubeconfig, &KubeConfigOptions::default())
                .await
                .unwrap();
        Client::try_from(config).unwrap()
    }

    fn make_test_context(client: Client) -> Arc<Context> {
        use kube::runtime::events::Reporter;
        Arc::new(Context {
            client,
            image_overrides: Default::default(),
            legacy_image_override_apps: Default::default(),
            reporter: Reporter {
                controller: "test".into(),
                instance: None,
            },
            watch_namespace: None,
            app_api_base_override: None,
            event_publish_tasks: tokio_util::task::TaskTracker::new(),
            login_holds: Default::default(),
            default_config_storage_class: None,
            operator_namespace: None,
        })
    }

    // ---- update_managed_stacks_gauge: a failed list must not leave the gauge stale with
    // no signal that it stopped updating (same pattern as #751, fixed here for MediaStack) ----
    //
    // Both guarantees asserted in one test: `MANAGED_STACKS_LIST_FAILURES_TOTAL` carries no
    // labels, so a second test incrementing the same global counter would race this one under
    // cargo's default parallel test execution.
    #[tokio::test]
    async fn update_managed_stacks_gauge_warns_and_counts_without_panicking_on_list_failure() {
        use wiremock::MockServer;

        // No Mock mounted for the mediastacks list endpoint, so the call fails (wiremock
        // returns 404 for any unmatched request) — the function must warn and count the
        // failure, never panic.
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let gauge_api = Api::<MediaStack>::namespaced(client, "test");

        let before = crate::metrics::MANAGED_STACKS_LIST_FAILURES_TOTAL
            .with_label_values(&[] as &[&str])
            .get();

        update_managed_stacks_gauge(&gauge_api).await;

        let after = crate::metrics::MANAGED_STACKS_LIST_FAILURES_TOTAL
            .with_label_values(&[] as &[&str])
            .get();
        // `>` rather than `==`: metrics.rs's own increment_managed_stacks_list_failure test
        // hits this same label combo on the same process-wide counter and may run
        // concurrently (#773).
        assert!(after > before, "before={before}, after={after}");
    }

    // ---- error_policy ----

    #[tokio::test]
    async fn error_policy_requeues_after_60s() {
        use servarr_crds::MediaStackSpec;
        use wiremock::MockServer;

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        let ctx = make_test_context(client);
        let stack = Arc::new(MediaStack::new("test-stack", MediaStackSpec::default()));
        let err = Error::Internal("test error");
        let action = error_policy(Arc::clone(&stack), &err, ctx);
        assert_eq!(action, Action::requeue(Duration::from_secs(60)));
    }

    // ---- patch_status ----

    #[tokio::test]
    async fn patch_status_patches_mediastack_status() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        Mock::given(method("PATCH"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/mediastacks/my-stack/status",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "apiVersion": "servarr.dev/v1alpha1",
                "kind": "MediaStack",
                "metadata": {
                    "name": "my-stack",
                    "namespace": "test",
                    "uid": "uid-1",
                    "resourceVersion": "2"
                },
                "spec": { "apps": [] }
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        let status = MediaStackStatus {
            phase: StackPhase::Pending,
            ..Default::default()
        };
        let result = patch_status(&client, "test", "my-stack", &status).await;
        assert!(result.is_ok(), "patch_status should succeed: {result:?}");
    }

    // ---- reconcile_nfs_server (no-NFS path) ----

    #[tokio::test]
    async fn reconcile_nfs_server_no_nfs_ignores_404() {
        use servarr_crds::MediaStackSpec;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let not_found = serde_json::json!({
            "apiVersion": "v1",
            "kind": "Status",
            "code": 404,
            "message": "not found",
            "reason": "NotFound",
            "status": "Failure"
        });

        Mock::given(method("DELETE"))
            .and(path(
                "/apis/apps/v1/namespaces/test/statefulsets/my-stack-nfs-server",
            ))
            .respond_with(ResponseTemplate::new(404).set_body_json(not_found.clone()))
            .expect(1)
            .mount(&mock_server)
            .await;

        Mock::given(method("DELETE"))
            .and(path("/api/v1/namespaces/test/services/my-stack-nfs-server"))
            .respond_with(ResponseTemplate::new(404).set_body_json(not_found))
            .expect(1)
            .mount(&mock_server)
            .await;

        let mut stack = MediaStack::new("my-stack", MediaStackSpec::default());
        stack.metadata.namespace = Some("test".into());
        stack.metadata.uid = Some("uid-1".into());
        stack.metadata.resource_version = Some("1".into());

        let pp = PatchParams::apply(FIELD_MANAGER).force();
        let result = reconcile_nfs_server(&stack, &client, "my-stack", "test", &pp).await;
        assert!(result.is_ok(), "should succeed even on 404: {result:?}");
        assert_eq!(result.unwrap(), None);
    }

    #[tokio::test]
    async fn a_refused_nfs_delete_names_the_server() {
        use servarr_crds::MediaStackSpec;
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;
        Mock::given(method("DELETE"))
            .respond_with(ResponseTemplate::new(500))
            .expect(2)
            .mount(&mock_server)
            .await;
        let mut stack = MediaStack::new("my-stack", MediaStackSpec::default());
        stack.metadata.namespace = Some("test".into());
        let pp = PatchParams::apply(FIELD_MANAGER).force();

        let error = reconcile_nfs_server(&stack, &client, "my-stack", "test", &pp)
            .await
            .expect_err("the delete is refused");

        assert!(
            error
                .to_string()
                .starts_with("cannot delete NFS server my-stack-nfs-server"),
            "{error}"
        );
    }

    // ------------------------------------------------------------------
    // read_child_ready (#721)
    //
    // A capturing tracing Layer, not a fixed dependency: `tracing_subscriber` (with the
    // `registry` feature, on by default) is already a dependency of this crate for
    // telemetry.rs. Lets the test assert a real API error is logged, not just silently
    // folded into "not ready" -- the whole point of the fix.
    // ------------------------------------------------------------------

    #[derive(Clone, Default)]
    struct CapturedEvents(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for CapturedEvents {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            struct MessageVisitor(String);
            impl tracing::field::Visit for MessageVisitor {
                fn record_debug(
                    &mut self,
                    field: &tracing::field::Field,
                    value: &dyn std::fmt::Debug,
                ) {
                    if field.name() == "message" {
                        self.0 = format!("{value:?}");
                    }
                }
            }
            let mut visitor = MessageVisitor(String::new());
            event.record(&mut visitor);
            self.0.lock().unwrap().push(visitor.0);
        }
    }

    #[tokio::test]
    async fn read_child_ready_returns_true_when_ready() {
        let mock_server = wiremock::MockServer::start().await;
        let client = crate::testutils::build_mock_client(&mock_server.uri()).await;
        let sa_api = Api::<ServarrApp>::namespaced(client.clone(), "test");

        let mut child = make_orphan("child-app", "test");
        child.status = Some(servarr_crds::ServarrAppStatus {
            ready: true,
            ..Default::default()
        });
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps/child-app",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(serde_json::to_value(&child).unwrap()),
            )
            .mount(&mock_server)
            .await;

        let ready = read_child_ready(&sa_api, "stack", "child-app").await;
        assert!(ready);
    }

    #[tokio::test]
    async fn read_child_ready_returns_false_and_warns_on_api_error() {
        use tracing_subscriber::layer::SubscriberExt;

        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::registry().with(CapturedEvents(events.clone()));
        let _guard = tracing::subscriber::set_default(subscriber);

        let mock_server = wiremock::MockServer::start().await;
        let client = crate::testutils::build_mock_client(&mock_server.uri()).await;
        let sa_api = Api::<ServarrApp>::namespaced(client.clone(), "test");

        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps/child-app",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(500).set_body_json(serde_json::json!({
                    "apiVersion": "v1",
                    "kind": "Status",
                    "status": "Failure",
                    "reason": "InternalError",
                    "code": 500
                })),
            )
            .mount(&mock_server)
            .await;

        let ready = read_child_ready(&sa_api, "stack", "child-app").await;
        assert!(!ready);

        let logged = events.lock().unwrap();
        assert!(
            logged
                .iter()
                .any(|msg| msg.contains("failed to read back child status")),
            "expected a warn! about the readback failure, got {logged:?}"
        );
    }

    // ------------------------------------------------------------------
    // cleanup_orphaned_children / DetachFailureCause (#549, #610)
    //
    // Unit-testable independently of the full reconcile wiremock harness: only the two API
    // calls this function itself makes (PVC PATCH, ServarrApp DELETE) are mocked -- no
    // MediaStack apply, child apply/get, or gauge list.
    // ------------------------------------------------------------------

    fn owner_stack() -> MediaStack {
        let mut stack = MediaStack::new("stack", Default::default());
        stack.metadata.uid = Some("stack-uid".to_string());
        stack
    }

    fn make_orphan(name: &str, ns: &str) -> ServarrApp {
        let mut app = ServarrApp::new(
            name,
            ServarrAppSpec {
                app: AppType::Radarr,
                ..Default::default()
            },
        );
        app.metadata.namespace = Some(ns.to_string());
        // `pvc::build_all` -> `common::owner_reference` needs a UID to build the
        // ownerReference.
        app.metadata.uid = Some("test-uid".to_string());
        app.metadata.owner_references = Some(vec![OwnerReference {
            api_version: "servarr.dev/v1alpha1".to_string(),
            kind: "MediaStack".to_string(),
            name: "stack".to_string(),
            uid: "stack-uid".to_string(),
            controller: Some(true),
            ..Default::default()
        }]);
        app
    }

    #[tokio::test]
    async fn cleanup_keeps_a_labeled_app_that_the_stack_does_not_own() {
        let mock_server = wiremock::MockServer::start().await;
        let client = crate::testutils::build_mock_client(&mock_server.uri()).await;
        let sa_api = Api::<ServarrApp>::namespaced(client.clone(), "test");
        let pvc_api = Api::<PersistentVolumeClaim>::namespaced(client.clone(), "test");

        let mut hand_made = make_orphan("files", "test");
        hand_made.metadata.owner_references = None;
        let existing = orphan_list(vec![hand_made]);

        let stuck = cleanup_orphaned_children(
            &sa_api,
            &pvc_api,
            &owner_stack(),
            &HashSet::new(),
            &existing,
        )
        .await;

        assert!(stuck.is_empty(), "got {stuck:?}");
        let requests = mock_server.received_requests().await.unwrap_or_default();
        assert!(
            requests.is_empty(),
            "the stack must not touch an app that it does not own: {requests:?}"
        );
    }

    #[tokio::test]
    async fn cleanup_keeps_an_app_that_another_object_owns() {
        let mock_server = wiremock::MockServer::start().await;
        let client = crate::testutils::build_mock_client(&mock_server.uri()).await;
        let sa_api = Api::<ServarrApp>::namespaced(client.clone(), "test");
        let pvc_api = Api::<PersistentVolumeClaim>::namespaced(client.clone(), "test");

        let others = [("MediaStack", "old-uid"), ("ServarrApp", "stack-uid")];
        let apps = others.map(|(kind, uid)| {
            let mut app = make_orphan("files", "test");
            for owner in app.metadata.owner_references.iter_mut().flatten() {
                owner.kind = kind.to_string();
                owner.uid = uid.to_string();
            }
            app
        });
        let existing = orphan_list(apps.to_vec());

        let stuck = cleanup_orphaned_children(
            &sa_api,
            &pvc_api,
            &owner_stack(),
            &HashSet::new(),
            &existing,
        )
        .await;
        assert!(stuck.is_empty(), "got {stuck:?}");

        let requests = mock_server.received_requests().await.unwrap_or_default();
        assert!(requests.is_empty(), "got {requests:?}");
    }

    fn orphan_list(orphans: Vec<ServarrApp>) -> ObjectList<ServarrApp> {
        ObjectList {
            types: Default::default(),
            metadata: Default::default(),
            items: orphans,
        }
    }

    #[tokio::test]
    async fn cleanup_orphaned_children_deletes_child_when_detach_succeeds() {
        let mock_server = wiremock::MockServer::start().await;
        let client = crate::testutils::build_mock_client(&mock_server.uri()).await;
        let sa_api = Api::<ServarrApp>::namespaced(client.clone(), "test");
        let pvc_api = Api::<PersistentVolumeClaim>::namespaced(client.clone(), "test");

        // Unmocked PVC PATCH -> wiremock's default 404, which `is_not_found` treats as
        // "already detached", not a failure.
        //
        // "kind": "Status" (not "ServarrApp") -- kube's `request_status` picks the response
        // type by that field, and a body claiming "ServarrApp" without the required `spec`
        // fails to deserialize (that gap is exactly what made the #722 regression test below
        // catch a bug hiding in *this* mock: it was never actually exercising a successful
        // delete, just a silently-swallowed serde error that happened to also not match
        // `is_not_found`).
        wiremock::Mock::given(wiremock::matchers::method("DELETE"))
            .and(wiremock::matchers::path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps/orphan-app",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "apiVersion": "v1",
                    "kind": "Status",
                    "status": "Success"
                })),
            )
            .expect(1)
            .mount(&mock_server)
            .await;

        let existing = orphan_list(vec![make_orphan("orphan-app", "test")]);
        let desired: HashSet<String> = HashSet::new();

        let stuck =
            cleanup_orphaned_children(&sa_api, &pvc_api, &owner_stack(), &desired, &existing).await;

        assert!(
            stuck.is_empty(),
            "no PVC-detach failure -> no stuck orphans, got {stuck:?}"
        );
        // The DELETE mock's expect(1) is verified when mock_server drops.
    }

    #[tokio::test]
    async fn cleanup_orphaned_children_tracks_stuck_delete_failure() {
        // #722: unlike a PVC-detach failure (tracked via `StuckOrphans` since #610/#673), a
        // failed child *delete* after a successful detach used to only get a `warn!` log line --
        // invisible outside logs. Must surface via `StuckOrphans` too.
        let mock_server = wiremock::MockServer::start().await;
        let client = crate::testutils::build_mock_client(&mock_server.uri()).await;
        let sa_api = Api::<ServarrApp>::namespaced(client.clone(), "test");
        let pvc_api = Api::<PersistentVolumeClaim>::namespaced(client.clone(), "test");

        // Unmocked PVC PATCH -> wiremock's default 404, "already detached" -- detach succeeds,
        // so the child reaches the delete call below.
        wiremock::Mock::given(wiremock::matchers::method("DELETE"))
            .and(wiremock::matchers::path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps/orphan-app",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(500).set_body_json(serde_json::json!({
                    "apiVersion": "v1",
                    "kind": "Status",
                    "status": "Failure",
                    "reason": "InternalError",
                    "code": 500
                })),
            )
            .mount(&mock_server)
            .await;

        let existing = orphan_list(vec![make_orphan("orphan-app", "test")]);
        let desired: HashSet<String> = HashSet::new();

        let stuck =
            cleanup_orphaned_children(&sa_api, &pvc_api, &owner_stack(), &desired, &existing).await;

        assert_eq!(stuck.delete_failed, vec!["orphan-app".to_string()]);
        assert!(stuck.forbidden.is_empty(), "got {stuck:?}");
        assert!(stuck.transient.is_empty(), "got {stuck:?}");
    }

    #[tokio::test]
    async fn cleanup_orphaned_children_classifies_403_as_forbidden() {
        let mock_server = wiremock::MockServer::start().await;
        let client = crate::testutils::build_mock_client(&mock_server.uri()).await;
        let sa_api = Api::<ServarrApp>::namespaced(client.clone(), "test");
        let pvc_api = Api::<PersistentVolumeClaim>::namespaced(client.clone(), "test");

        wiremock::Mock::given(wiremock::matchers::method("PATCH"))
            .and(wiremock::matchers::path(
                "/api/v1/namespaces/test/persistentvolumeclaims/orphan-app-config",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(403).set_body_json(serde_json::json!({
                    "apiVersion": "v1",
                    "kind": "Status",
                    "status": "Failure",
                    "reason": "Forbidden",
                    "code": 403
                })),
            )
            .mount(&mock_server)
            .await;

        let existing = orphan_list(vec![make_orphan("orphan-app", "test")]);
        let desired: HashSet<String> = HashSet::new();

        let stuck =
            cleanup_orphaned_children(&sa_api, &pvc_api, &owner_stack(), &desired, &existing).await;

        assert_eq!(stuck.forbidden, vec!["orphan-app".to_string()]);
        assert!(stuck.transient.is_empty(), "got {stuck:?}");
    }

    #[tokio::test]
    async fn cleanup_orphaned_children_classifies_401_as_forbidden() {
        // #610 review: an earlier draft classified only 403, silently treating an expired or
        // rotated ServiceAccount token (401) as "may self-resolve on retry" when it never will.
        let mock_server = wiremock::MockServer::start().await;
        let client = crate::testutils::build_mock_client(&mock_server.uri()).await;
        let sa_api = Api::<ServarrApp>::namespaced(client.clone(), "test");
        let pvc_api = Api::<PersistentVolumeClaim>::namespaced(client.clone(), "test");

        wiremock::Mock::given(wiremock::matchers::method("PATCH"))
            .and(wiremock::matchers::path(
                "/api/v1/namespaces/test/persistentvolumeclaims/orphan-app-config",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(401).set_body_json(serde_json::json!({
                    "apiVersion": "v1",
                    "kind": "Status",
                    "status": "Failure",
                    "reason": "Unauthorized",
                    "code": 401
                })),
            )
            .mount(&mock_server)
            .await;

        let existing = orphan_list(vec![make_orphan("orphan-app", "test")]);
        let desired: HashSet<String> = HashSet::new();

        let stuck =
            cleanup_orphaned_children(&sa_api, &pvc_api, &owner_stack(), &desired, &existing).await;

        assert_eq!(stuck.forbidden, vec!["orphan-app".to_string()]);
        assert!(stuck.transient.is_empty(), "got {stuck:?}");
    }

    #[tokio::test]
    async fn cleanup_orphaned_children_classifies_500_as_transient() {
        let mock_server = wiremock::MockServer::start().await;
        let client = crate::testutils::build_mock_client(&mock_server.uri()).await;
        let sa_api = Api::<ServarrApp>::namespaced(client.clone(), "test");
        let pvc_api = Api::<PersistentVolumeClaim>::namespaced(client.clone(), "test");

        wiremock::Mock::given(wiremock::matchers::method("PATCH"))
            .and(wiremock::matchers::path(
                "/api/v1/namespaces/test/persistentvolumeclaims/orphan-app-config",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(500).set_body_json(serde_json::json!({
                    "apiVersion": "v1",
                    "kind": "Status",
                    "status": "Failure",
                    "reason": "InternalError",
                    "code": 500
                })),
            )
            .mount(&mock_server)
            .await;

        let existing = orphan_list(vec![make_orphan("orphan-app", "test")]);
        let desired: HashSet<String> = HashSet::new();

        let stuck =
            cleanup_orphaned_children(&sa_api, &pvc_api, &owner_stack(), &desired, &existing).await;

        assert_eq!(stuck.transient, vec!["orphan-app".to_string()]);
        assert!(stuck.forbidden.is_empty(), "got {stuck:?}");
    }

    #[tokio::test]
    async fn cleanup_orphaned_children_mount_collision_falls_back_and_classifies_list_failure() {
        // #673: `pvc::build_all` can fail before it ever issues a PVC PATCH -- a
        // `resolve_persistence` mount-path collision that the (optional) admission webhook
        // didn't catch. #719 added a namespace-wide ownerReference-based fallback lookup for
        // this case; when the fallback's own list call ALSO fails (here: a transient 500), the
        // failure must be classified by `DetachFailureCause::from_kube_error`, not hardcoded to
        // `ConfigError` -- otherwise on-call is told "needs a manual spec.persistence fix" for
        // what might just be a transient API hiccup (silent-failure-hunter follow-up on #719).
        let mock_server = wiremock::MockServer::start().await;
        let client = crate::testutils::build_mock_client(&mock_server.uri()).await;
        let sa_api = Api::<ServarrApp>::namespaced(client.clone(), "test");
        let pvc_api = Api::<PersistentVolumeClaim>::namespaced(client.clone(), "test");

        let mut orphan = make_orphan("orphan-app", "test");
        orphan.spec.persistence = Some(servarr_crds::PersistenceSpec {
            volumes: vec![],
            nfs_mounts: vec![servarr_crds::NfsMount {
                name: "downloads-nfs".into(),
                server: "nas.local".into(),
                path: "/export/downloads".into(),
                mount_path: "/downloads".into(),
                read_only: false,
            }],
            removed_default_volumes: vec![],
        });

        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(
                "/api/v1/namespaces/test/persistentvolumeclaims",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(500).set_body_json(serde_json::json!({
                    "apiVersion": "v1",
                    "kind": "Status",
                    "status": "Failure",
                    "reason": "InternalError",
                    "code": 500
                })),
            )
            .mount(&mock_server)
            .await;

        let existing = orphan_list(vec![orphan]);
        let desired: HashSet<String> = HashSet::new();

        let stuck =
            cleanup_orphaned_children(&sa_api, &pvc_api, &owner_stack(), &desired, &existing).await;

        assert_eq!(
            stuck.transient,
            vec!["orphan-app".to_string()],
            "got {stuck:?}"
        );
        assert!(stuck.forbidden.is_empty(), "got {stuck:?}");
    }

    #[tokio::test]
    async fn cleanup_orphaned_children_falls_back_to_ownerref_lookup_when_build_all_fails() {
        // #719: `pvc::build_all`'s `Err` branch used to give up entirely -- the only way it
        // found a child's PVCs was recomputing their names via the same call that just failed,
        // so the PVC ownerReference detach (and the child delete) never ran. That leaves the
        // PVC still owned by the child, so a later stack delete cascades GC into it -- the
        // exact data loss the detach step exists to prevent. Falls back to a namespace-wide PVC
        // list filtered by ownerReference UID (not by label -- a label match alone could catch
        // an unrelated third-party PVC, see the security-audit follow-up test below) so the
        // detach still runs even though `pvc::build_all` can't recompute the PVC's name.
        let mock_server = wiremock::MockServer::start().await;
        let client = crate::testutils::build_mock_client(&mock_server.uri()).await;
        let sa_api = Api::<ServarrApp>::namespaced(client.clone(), "test");
        let pvc_api = Api::<PersistentVolumeClaim>::namespaced(client.clone(), "test");

        let mut orphan = make_orphan("orphan-app", "test");
        orphan.spec.persistence = Some(servarr_crds::PersistenceSpec {
            volumes: vec![],
            nfs_mounts: vec![servarr_crds::NfsMount {
                name: "downloads-nfs".into(),
                server: "nas.local".into(),
                path: "/export/downloads".into(),
                mount_path: "/downloads".into(),
                read_only: false,
            }],
            removed_default_volumes: vec![],
        });

        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(
                "/api/v1/namespaces/test/persistentvolumeclaims",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "apiVersion": "v1",
                    "kind": "PersistentVolumeClaimList",
                    "items": [{
                        "apiVersion": "v1",
                        "kind": "PersistentVolumeClaim",
                        "metadata": {
                            "name": "orphan-app-config",
                            "namespace": "test",
                            "ownerReferences": [{
                                "apiVersion": "servarr.dev/v1alpha1",
                                "kind": "ServarrApp",
                                "name": "orphan-app",
                                "uid": "test-uid",
                                "controller": true
                            }]
                        }
                    }]
                })),
            )
            .expect(1)
            .mount(&mock_server)
            .await;

        wiremock::Mock::given(wiremock::matchers::method("PATCH"))
            .and(wiremock::matchers::path(
                "/api/v1/namespaces/test/persistentvolumeclaims/orphan-app-config",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "apiVersion": "v1",
                    "kind": "PersistentVolumeClaim",
                    "metadata": { "name": "orphan-app-config", "namespace": "test" }
                })),
            )
            .expect(1)
            .mount(&mock_server)
            .await;

        wiremock::Mock::given(wiremock::matchers::method("DELETE"))
            .and(wiremock::matchers::path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps/orphan-app",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "apiVersion": "v1",
                    "kind": "Status",
                    "status": "Success"
                })),
            )
            .expect(1)
            .mount(&mock_server)
            .await;

        let existing = orphan_list(vec![orphan]);
        let desired: HashSet<String> = HashSet::new();

        let stuck =
            cleanup_orphaned_children(&sa_api, &pvc_api, &owner_stack(), &desired, &existing).await;

        assert!(
            stuck.is_empty(),
            "ownerReference-based fallback found and detached the truly-owned PVC -> no stuck \
             orphan, got {stuck:?}"
        );
        // The GET/PATCH/DELETE mocks' expect(1) are verified when mock_server drops.
    }

    #[tokio::test]
    async fn cleanup_orphaned_children_fallback_skips_unowned_pvc_with_matching_label() {
        // Security-audit follow-up on #719: `app.kubernetes.io/instance` is a standard label
        // other tools (e.g. Helm) also set to their own release name, so a same-namespace PVC
        // this operator never created could carry a matching instance label without being
        // owned by this child. The fallback must filter by ownerReference UID, not by label, so
        // it never detaches a PVC it doesn't own.
        let mock_server = wiremock::MockServer::start().await;
        let client = crate::testutils::build_mock_client(&mock_server.uri()).await;
        let sa_api = Api::<ServarrApp>::namespaced(client.clone(), "test");
        let pvc_api = Api::<PersistentVolumeClaim>::namespaced(client.clone(), "test");

        let mut orphan = make_orphan("orphan-app", "test");
        orphan.spec.persistence = Some(servarr_crds::PersistenceSpec {
            volumes: vec![],
            nfs_mounts: vec![servarr_crds::NfsMount {
                name: "downloads-nfs".into(),
                server: "nas.local".into(),
                path: "/export/downloads".into(),
                mount_path: "/downloads".into(),
                read_only: false,
            }],
            removed_default_volumes: vec![],
        });

        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(
                "/api/v1/namespaces/test/persistentvolumeclaims",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "apiVersion": "v1",
                    "kind": "PersistentVolumeClaimList",
                    "items": [{
                        "apiVersion": "v1",
                        "kind": "PersistentVolumeClaim",
                        "metadata": {
                            "name": "unrelated-helm-release-orphan-app",
                            "namespace": "test",
                            "labels": { "app.kubernetes.io/instance": "orphan-app" }
                        }
                    }]
                })),
            )
            .mount(&mock_server)
            .await;

        // The unowned PVC must never be patched.
        wiremock::Mock::given(wiremock::matchers::method("PATCH"))
            .and(wiremock::matchers::path(
                "/api/v1/namespaces/test/persistentvolumeclaims/unrelated-helm-release-orphan-app",
            ))
            .respond_with(wiremock::ResponseTemplate::new(200))
            .expect(0)
            .mount(&mock_server)
            .await;

        wiremock::Mock::given(wiremock::matchers::method("DELETE"))
            .and(wiremock::matchers::path(
                "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps/orphan-app",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "apiVersion": "v1",
                    "kind": "Status",
                    "status": "Success"
                })),
            )
            .expect(1)
            .mount(&mock_server)
            .await;

        let existing = orphan_list(vec![orphan]);
        let desired: HashSet<String> = HashSet::new();

        let stuck =
            cleanup_orphaned_children(&sa_api, &pvc_api, &owner_stack(), &desired, &existing).await;

        assert!(
            stuck.is_empty(),
            "no PVC actually owned by this child -> safe to proceed, got {stuck:?}"
        );
        // The PATCH mock's expect(0) verifies the unowned PVC was never touched; the DELETE
        // mock's expect(1) verifies cleanup still proceeded.
    }

    #[test]
    fn detach_failure_cause_most_severe_prefers_forbidden() {
        assert_eq!(
            DetachFailureCause::Transient.most_severe(DetachFailureCause::Forbidden),
            DetachFailureCause::Forbidden
        );
        assert_eq!(
            DetachFailureCause::Forbidden.most_severe(DetachFailureCause::Transient),
            DetachFailureCause::Forbidden
        );
        assert_eq!(
            DetachFailureCause::Transient.most_severe(DetachFailureCause::Transient),
            DetachFailureCause::Transient
        );
    }

    mod stuck_orphans_proptests {
        use super::*;
        use proptest::prelude::*;

        fn any_cause() -> impl Strategy<Value = DetachFailureCause> {
            proptest::sample::select(&[
                DetachFailureCause::Forbidden,
                DetachFailureCause::Transient,
            ])
        }

        proptest! {
            #[test]
            fn most_severe_is_commutative_and_idempotent(a in any_cause(), b in any_cause()) {
                prop_assert_eq!(a.most_severe(b), b.most_severe(a));
                prop_assert_eq!(a.most_severe(a), a);
            }

            #[test]
            fn most_severe_is_associative(a in any_cause(), b in any_cause(), c in any_cause()) {
                // #719 follow-up (property-test-gap-finder): `detach_pvc_owner_refs` folds
                // `most_severe` over an arbitrary-order sequence of PVC-patch failures, so the
                // fold's result must not depend on how the sequence associates.
                prop_assert_eq!(
                    a.most_severe(b).most_severe(c),
                    a.most_severe(b.most_severe(c))
                );
            }

            #[test]
            fn most_severe_fold_is_order_independent(causes in proptest::collection::vec(any_cause(), 1..8)) {
                let forward = causes.iter().copied().reduce(DetachFailureCause::most_severe);
                let mut reversed = causes.clone();
                reversed.reverse();
                let backward = reversed.iter().copied().reduce(DetachFailureCause::most_severe);
                prop_assert_eq!(forward, backward);
            }

            #[test]
            fn len_and_is_empty_agree(
                forbidden in proptest::collection::vec("[a-z-]{1,8}", 0..4),
                transient in proptest::collection::vec("[a-z-]{1,8}", 0..4),
                delete_failed in proptest::collection::vec("[a-z-]{1,8}", 0..4),
            ) {
                let stuck = StuckOrphans {
                    forbidden: forbidden.clone(),
                    transient: transient.clone(),
                    delete_failed: delete_failed.clone(),
                };
                prop_assert_eq!(
                    stuck.len(),
                    forbidden.len() + transient.len() + delete_failed.len()
                );
                // Deliberately comparing `len() == 0` against `is_empty()` -- this is the
                // invariant under test, not a style choice `is_empty()` would make tautological.
                #[expect(clippy::len_zero, reason = "cross-checking is_empty() against len()")]
                let len_is_zero = stuck.len() == 0;
                prop_assert_eq!(stuck.is_empty(), len_is_zero);
            }
        }
    }
}

#[cfg(test)]
#[path = "media_stack_detach_tests.rs"]
mod detach_tests;
