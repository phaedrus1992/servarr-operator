//! Kubernetes Events that the controller publishes.

use super::*;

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
pub(super) struct TenantEvent {
    pub(super) type_: EventType,
    pub(super) reason: &'static str,
    pub(super) note: TenantSafeMessage,
    pub(super) action: &'static str,
}

/// The largest `note` the `events.k8s.io/v1` API accepts, in bytes.
///
/// The API server measures this field in bytes, not characters. Several notes here contain an
/// em dash, which is 3 bytes, so a character count would let an oversized note through.
pub(super) const MAX_EVENT_NOTE_BYTES: usize = 1024;

/// Cut `note` to the length the Events API accepts.
///
/// An oversized note makes the API server reject the publish, so the tenant loses the whole
/// event rather than the tail of one message. Some call sites cap their own input, but a cap
/// repeated at each call site drifts as sites are added. Every note passes through
/// [`publish_event`], so the guard belongs here instead. (#747)
///
/// The cut lands on a character boundary. A byte-count cut through a multi-byte character
/// would panic.
pub(super) fn clamp_event_note(note: &str) -> String {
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
pub(super) async fn publish_event(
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
pub(super) async fn publish_deprecated_image_override(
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
pub(super) async fn publish_reconcile_success(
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
