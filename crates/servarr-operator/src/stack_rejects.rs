//! Child apps of a `MediaStack` that the API server refused (#931).

use servarr_api::TenantSafeMessage;
use servarr_api::k8s::kube_err_public_summary;
use servarr_crds::Condition;

/// The denial text the API server writes when this webhook rejects an object.
/// Match the whole prefix, so a message from another webhook that only names
/// this webhook does not pass through unredacted.
const OWN_WEBHOOK_DENIED: &str =
    "admission webhook \"validate.servarrapp.servarr.dev\" denied the request:";
/// The rejected children that one condition message names.
const NAMED: usize = 5;

/// The reason when the API server refused this object itself, or `None` for a fault that
/// can affect every child, such as missing RBAC or a missing CRD.
pub(crate) fn rejection(error: &kube::Error) -> Option<String> {
    let kube::Error::Api(status) = error else {
        return None;
    };
    let denied = status.message.contains("denied the request");
    let over_quota = status.code == 403 && status.message.contains("exceeded quota");
    if !(denied || over_quota || matches!(status.code, 400 | 422)) {
        return None;
    }
    if status.message.starts_with(OWN_WEBHOOK_DENIED) {
        return Some(status.message.clone());
    }
    // A field path is safe to show. The message text can hold details of the cluster.
    let fields: Vec<&str> = status
        .details
        .iter()
        .flat_map(|details| &details.causes)
        .map(|cause| cause.field.as_str())
        .filter(|field| !field.is_empty())
        .collect();
    let summary = kube_err_public_summary(error);
    if fields.is_empty() {
        Some(summary)
    } else {
        Some(format!("{summary}, field(s): {}", fields.join(", ")))
    }
}

/// The `ChildrenApplied` condition of the stack.
pub(crate) fn condition(rejected: &[String], now: &str) -> Condition {
    if rejected.is_empty() {
        return Condition::ok(
            "ChildrenApplied",
            "AllApplied",
            TenantSafeMessage::new("every child app was accepted"),
            now,
        );
    }
    let mut named = rejected
        .iter()
        .take(NAMED)
        .cloned()
        .collect::<Vec<_>>()
        .join("; ");
    let more = rejected.len().saturating_sub(NAMED);
    if more > 0 {
        named = format!("{named} and {more} more");
    }
    Condition::fail(
        "ChildrenApplied",
        "ChildRejected",
        TenantSafeMessage::new(format!("{} child app(s) rejected: {named}", rejected.len())),
        now,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api_error(code: u16, message: &str) -> kube::Error {
        kube::Error::Api(Box::new(kube::core::Status {
            code,
            message: message.to_string(),
            ..Default::default()
        }))
    }

    #[test]
    fn only_a_refusal_of_the_object_is_a_rejection() {
        let own = format!("{OWN_WEBHOOK_DENIED} bad uid");
        assert_eq!(rejection(&api_error(400, &own)), Some(own));
        let other = rejection(&api_error(422, "secret-name is invalid")).expect("rejection");
        assert!(!other.contains("secret-name"), "{other}");
        for code in [401, 403, 404, 409, 429, 500, 503] {
            assert_eq!(rejection(&api_error(code, "x")), None, "{code}");
        }
    }

    #[test]
    fn another_webhook_that_names_this_webhook_is_redacted() {
        let other = "admission webhook \"policy.example.com\" denied the request: \
                     validate.servarrapp.servarr.dev is not allowed here";
        let result = rejection(&api_error(403, other)).expect("rejection");
        assert!(
            !result.contains("validate.servarrapp.servarr.dev"),
            "{result}"
        );
    }

    #[test]
    fn the_condition_names_the_rejected_children() {
        let rejected: Vec<String> = (1..=6).map(|i| format!("app{i}: no")).collect();
        let condition = condition(&rejected, "2026-01-01T00:00:00Z");
        assert_eq!(condition.status, "False");
        assert!(
            condition
                .message
                .starts_with("6 child app(s) rejected: app1: no")
        );
        assert!(condition.message.ends_with("and 1 more"));
    }
}
