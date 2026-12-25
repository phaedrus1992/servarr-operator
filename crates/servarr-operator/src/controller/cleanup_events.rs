//! The Events of a finalizer cleanup.

use kube::runtime::events::{EventType, Recorder};
use servarr_api::TenantSafeMessage;

/// Publish the Normal event for a successful finalizer cleanup (shared by the Prowlarr and
/// Seerr cleanup bodies).
pub(super) async fn publish_cleanup_normal(
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    reason: &'static str,
    note: TenantSafeMessage,
) {
    super::publish_event(
        recorder,
        obj_ref,
        super::TenantEvent {
            type_: EventType::Normal,
            reason,
            note,
            action: "Finalize",
        },
    )
    .await;
}

/// Publish the Warning event (reason `CleanupFailed`) for a failed finalizer cleanup, shared
/// by the Prowlarr and Seerr cleanup wrappers. The note carries the tenant-safe message
/// from the propagated cleanup error. Deliberately doesn't vary by `RetryOutlook` -- see the
/// comment at the `finish_cleanup` call site for why that distinction stays operator-log-only.
pub(super) async fn publish_cleanup_failed(
    recorder: &Recorder,
    obj_ref: &k8s_openapi::api::core::v1::ObjectReference,
    msg: &TenantSafeMessage,
) {
    // A failure to publish means the tenant never learns cleanup failed. publish_event warns
    // and counts the failure metric, so the loss is visible in the operator log and in
    // metrics rather than swallowed. (#708)
    super::publish_event(
        recorder,
        obj_ref,
        super::TenantEvent {
            type_: EventType::Warning,
            reason: "CleanupFailed",
            note: msg.clone(),
            action: "Finalize",
        },
    )
    .await;
}
