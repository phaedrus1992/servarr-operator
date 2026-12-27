//! How a cleanup failure is classified: whether the downstream target is provably
//! gone (`Terminal`) or might still succeed (`Transient`), and whether a retry is
//! expected to help. See #451 and #669.

use servarr_api::TenantSafeMessage;
use servarr_api::k8s::{is_kube_not_found, is_kube_permission_denied};

/// Whether a cleanup failure proves the downstream target is already gone (`Terminal` — safe to
/// treat as idempotent success, since retrying can never make an absent target more absent) or
/// might still succeed on a later attempt (`Transient` — must keep the finalizer so the cleanup
/// is retried, never silently dropped). See #451.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CleanupSeverity {
    Terminal,
    Transient,
}

/// For a `Transient` cleanup failure, whether retrying is expected to eventually succeed on its
/// own (#669, same shape as #610's `DetachFailureCause`): a permission failure (401/403, a bad
/// API key) needs a manual fix and will retry forever without one, while a genuine 5xx/network
/// blip may clear on its own. `Terminal` failures don't need this distinction -- they already
/// stop retrying.
///
/// Deliberately doesn't change `finish_cleanup`'s retry/drop-finalizer decision: a `Transient`
/// permission failure still keeps the finalizer and retries, same as before this was added.
/// Silently dropping the finalizer because of an RBAC/API-key problem would abandon the
/// downstream Prowlarr/Seerr cleanup outright, which is worse than retrying forever with a
/// clearer diagnostic. This only enriches the `CleanupFailed` Event/log so on-call can tell
/// "will probably clear on its own" from "needs a human to fix a credential."
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RetryOutlook {
    /// May succeed on a later attempt without intervention.
    MaySelfResolve,
    /// Needs a manual fix (credential, RBAC, API key, malformed config) -- will retry forever
    /// without one.
    NeedsManualFix,
}

/// Classifies an error's [`CleanupSeverity`] and, for `Transient` failures, its [`RetryOutlook`].
/// Implemented only for the concrete error types the cleanup path actually produces
/// (`kube::Error`, `SecretError`, `ApiError`) — deliberately no blanket/default impl for either
/// method, so a new error type flowing through [`CleanupMapErr`] must get an explicit, reviewed
/// classification rather than silently defaulting to one outcome or the other.
pub(super) trait ClassifyCleanupSeverity {
    fn cleanup_severity(&self) -> CleanupSeverity;
    fn retry_outlook(&self) -> RetryOutlook;
}

impl ClassifyCleanupSeverity for kube::Error {
    fn cleanup_severity(&self) -> CleanupSeverity {
        // The API server has no such object (Secret, ServarrApp, ...) — provably absent. Uses
        // the shared `is_kube_not_found` predicate (see #659/#660) so the underlying 404 check
        // stays in one place; the Terminal/Transient retry duality built on top of it here is
        // specific to the finalizer-cleanup path and isn't shared further.
        if is_kube_not_found(self) {
            CleanupSeverity::Terminal
        } else {
            CleanupSeverity::Transient
        }
    }

    fn retry_outlook(&self) -> RetryOutlook {
        // Matched exhaustively (kube::Error is not #[non_exhaustive] as of kube 5.3.0) rather
        // than an if/else with an implicit catch-all: a boolean check that only special-cased
        // permission errors would silently default every other variant to MaySelfResolve,
        // exactly the "new error type defaults to one outcome silently" failure mode this
        // trait's own doc comment says not to allow. If `kube` adds a variant, this becomes a
        // compile error here instead of a silent misclassification.
        match self {
            kube::Error::Api(_) if is_kube_permission_denied(self) => RetryOutlook::NeedsManualFix,
            // Any other 4xx (except 429, which is genuinely retry-friendly -- rate limiting)
            // means the request itself is malformed or otherwise rejected; retrying an
            // identical request gets the identical rejection every time.
            kube::Error::Api(status) if (400..500).contains(&status.code) && status.code != 429 => {
                RetryOutlook::NeedsManualFix
            }
            // 5xx, 429, or an unusual/unmapped code -- treat as a server-side condition that
            // can plausibly clear on its own.
            kube::Error::Api(_) => RetryOutlook::MaySelfResolve,
            // Credential/exec-plugin, proxy/TLS, kubeconfig, and API-discovery/schema problems
            // (Discovery wraps DiscoveryError's own InvalidGroupVersion/MissingKind/
            // MissingApiGroup/MissingResource/EmptyApiGroup variants) are all static config
            // issues: deterministic given the same input, so retrying changes nothing without
            // a human fixing the underlying config.
            kube::Error::Auth(_)
            | kube::Error::RustlsTls(_)
            | kube::Error::TlsRequired
            | kube::Error::ProxyProtocolUnsupported { .. }
            | kube::Error::ProxyProtocolDisabled { .. }
            | kube::Error::InferConfig(_)
            | kube::Error::InferKubeconfig(_)
            | kube::Error::Discovery(_)
            | kube::Error::SerdeError(_)
            | kube::Error::BuildRequest(_)
            | kube::Error::HttpError(_)
            | kube::Error::FromUtf8(_)
            | kube::Error::LinesCodecMaxLineLengthExceeded => RetryOutlook::NeedsManualFix,
            // Transport/connection-level -- a network blip that can plausibly clear on its own.
            kube::Error::HyperError(_) | kube::Error::Service(_) | kube::Error::ReadEvents(_) => {
                RetryOutlook::MaySelfResolve
            }
        }
    }
}

impl ClassifyCleanupSeverity for servarr_api::k8s::SecretError {
    fn cleanup_severity(&self) -> CleanupSeverity {
        match self {
            Self::Kube(e) => e.cleanup_severity(),
            // The Secret exists but is missing data/the key, or the value is empty or not UTF-8. A
            // configuration fault is not proof the downstream state is absent. Keep retrying:
            // an operator fixing the Secret shouldn't need the app re-deleted to unstick cleanup.
            Self::NoData { .. }
            | Self::KeyNotFound { .. }
            | Self::InvalidUtf8 { .. }
            | Self::EmptyValue { .. } => CleanupSeverity::Transient,
        }
    }

    fn retry_outlook(&self) -> RetryOutlook {
        match self {
            Self::Kube(e) => e.retry_outlook(),
            // Same reasoning as `cleanup_severity` above: this needs a human to fix the
            // Secret's contents, not a passive retry.
            Self::NoData { .. }
            | Self::KeyNotFound { .. }
            | Self::InvalidUtf8 { .. }
            | Self::EmptyValue { .. } => RetryOutlook::NeedsManualFix,
        }
    }
}

impl ClassifyCleanupSeverity for servarr_api::ApiError {
    fn cleanup_severity(&self) -> CleanupSeverity {
        match self {
            // The downstream *arr app returned 404 for the registration/instance we tried to
            // read or delete — already gone.
            Self::ApiResponse { status: 404, .. } => CleanupSeverity::Terminal,
            _ => CleanupSeverity::Transient,
        }
    }

    fn retry_outlook(&self) -> RetryOutlook {
        match self {
            // A client that follows no redirect returns the 3xx itself.
            // Any 4xx from the downstream *arr app (except 429, genuinely retry-friendly rate
            // limiting) means the request was rejected -- an identical retry gets an identical
            // rejection, whether that's 401/403 (bad apiKeySecret) or 400/422 (malformed
            // request). An API key the client itself already rejected as malformed, or a
            // malformed base URL, are the same static-config-problem class one layer earlier.
            Self::ApiResponse { status, .. } if (300..500).contains(status) && *status != 429 => {
                RetryOutlook::NeedsManualFix
            }
            Self::InvalidApiKey | Self::InvalidUrl(_) => RetryOutlook::NeedsManualFix,
            // A refused redirect fails the same way on every retry (#1039).
            error if error.is_redirect_refused() => RetryOutlook::NeedsManualFix,
            // `Request` and `Transport` (DNS, connect, timeout, decode) and `OperationFailed` (the
            // downstream app rejected the operation with a free-text message we can't reliably
            // classify further) are left as may-self-resolve, matching the prior undifferentiated
            // behavior for both. Any other ApiResponse status (5xx, 429, or unmapped) is a
            // server-side condition that can plausibly clear on its own.
            Self::ApiResponse { .. }
            | Self::RateLimited { .. }
            | Self::Request(_)
            | Self::OperationFailed { .. }
            | Self::IncompleteSnapshot(_)
            | Self::UnexpectedPage(_)
            | Self::Rejected(_)
            | Self::Transport { .. } => RetryOutlook::MaySelfResolve,
        }
    }
}

/// A cleanup body's failure: the `error` side carries full detail for the operator log, the
/// `tenant_msg` side is tenant-safe for the Kubernetes Event, `severity` tells the wrapper (via
/// [`finish_cleanup`]) whether to retry or treat the target as already gone, and `retry_outlook`
/// (meaningful only when `severity` is `Transient`) tells it whether that retry is expected to
/// help. Call sites keep the already-log-safe `Display` (backed by `kube_err_summary()` for the
/// `Kube` variant) for `error`, and route the same error through `TenantSafeMessage` for
/// `tenant_msg`.
#[derive(Debug)]
pub(super) struct CleanupFailure {
    pub(super) error: anyhow::Error,
    pub(super) tenant_msg: TenantSafeMessage,
    pub(super) severity: CleanupSeverity,
    pub(super) retry_outlook: RetryOutlook,
}

/// Turns a single error into a [`CleanupFailure`].
///
/// `prefix` is a short, static description of the failing operation; the sanitizer's summary
/// of `e` is joined after it with `": "`. Callers must not include the separator in `prefix`.
pub(super) trait CleanupMapErr<T> {
    type Error;
    fn cleanup_map_err<F>(self, prefix: &str, summary: F) -> Result<T, CleanupFailure>
    where
        F: FnOnce(&Self::Error) -> String;

    /// Like [`Self::cleanup_map_err`], but always classifies the failure as
    /// [`CleanupSeverity::Transient`], ignoring what [`ClassifyCleanupSeverity`] would otherwise
    /// say. Use this for LIST/collection calls (`Api::list`, `list_applications`,
    /// `list_sonarr`/`list_radarr`): a 404 there means the *endpoint* wasn't found (wrong route,
    /// CRD not yet served, misconfigured `urlBase`) — a real, retryable problem — not that the
    /// specific cleanup target is gone. [`ClassifyCleanupSeverity`] can't tell GET-by-id/DELETE
    /// apart from LIST from the error alone, so the call site must say which kind it is.
    fn cleanup_map_err_transient<F>(self, prefix: &str, summary: F) -> Result<T, CleanupFailure>
    where
        F: FnOnce(&Self::Error) -> String;
}

impl<T, E> CleanupMapErr<T> for Result<T, E>
where
    E: Into<TenantSafeMessage> + ClassifyCleanupSeverity,
{
    type Error = E;
    fn cleanup_map_err<F>(self, prefix: &str, summary: F) -> Result<T, CleanupFailure>
    where
        F: FnOnce(&E) -> String,
    {
        self.map_err(|e| {
            let severity = e.cleanup_severity();
            let retry_outlook = e.retry_outlook();
            CleanupFailure {
                error: anyhow::anyhow!("{prefix}: {}", summary(&e)),
                tenant_msg: e.into(),
                severity,
                retry_outlook,
            }
        })
    }

    fn cleanup_map_err_transient<F>(self, prefix: &str, summary: F) -> Result<T, CleanupFailure>
    where
        F: FnOnce(&E) -> String,
    {
        self.map_err(|e| {
            // Only `severity` is forced to `Transient` here (see the doc comment above) --
            // `retry_outlook` still reflects the real error, since a LIST call can fail on a
            // permission problem just as easily as a GET/DELETE can.
            let retry_outlook = e.retry_outlook();
            CleanupFailure {
                error: anyhow::anyhow!("{prefix}: {}", summary(&e)),
                tenant_msg: e.into(),
                severity: CleanupSeverity::Transient,
                retry_outlook,
            }
        })
    }
}

/// Map a curated-string failure (e.g. `AppDefaults::for_app`) into a [`CleanupFailure`]. The
/// anyhow message is `{ctx}: {e}`; the tenant-safe message is the curated string itself. Always
/// [`CleanupSeverity::Transient`] — a curated-string failure here means the app type's compiled
/// defaults didn't load, a config/programming problem unrelated to whether the downstream target
/// exists, so it must keep retrying rather than being folded into idempotent success. Always
/// [`RetryOutlook::NeedsManualFix`] too: a broken `image-defaults.toml` needs a redeploy, not a
/// passive retry.
pub(super) fn cleanup_err_new(e: String, ctx: &str) -> CleanupFailure {
    CleanupFailure {
        error: anyhow::anyhow!("{ctx}: {e}"),
        tenant_msg: TenantSafeMessage::new(e),
        severity: CleanupSeverity::Transient,
        retry_outlook: RetryOutlook::NeedsManualFix,
    }
}

#[cfg(test)]
mod redirect_outlook_tests {
    use super::*;

    #[test]
    fn an_empty_secret_value_keeps_retrying_and_needs_a_manual_fix() {
        let error = servarr_api::k8s::SecretError::EmptyValue {
            name: "admin".to_string(),
            key: "password".to_string(),
        };

        assert!(matches!(
            error.cleanup_severity(),
            CleanupSeverity::Transient
        ));
        assert!(matches!(
            error.retry_outlook(),
            RetryOutlook::NeedsManualFix
        ));
    }

    #[test]
    fn a_refused_redirect_needs_a_manual_fix() {
        let refused = servarr_api::ApiError::Transport {
            kind: "redirect refused",
            detail: String::new(),
        };
        let timeout = servarr_api::ApiError::Transport {
            kind: "timeout",
            detail: String::new(),
        };

        assert!(matches!(
            refused.retry_outlook(),
            RetryOutlook::NeedsManualFix
        ));
        assert!(matches!(
            timeout.retry_outlook(),
            RetryOutlook::MaySelfResolve
        ));
    }

    #[test]
    fn an_unfollowed_redirect_response_needs_a_manual_fix() {
        let error = servarr_api::ApiError::ApiResponse {
            status: 302,
            body: String::new(),
        };

        assert!(matches!(
            error.retry_outlook(),
            RetryOutlook::NeedsManualFix
        ));
    }

    #[test]
    fn a_status_needs_a_manual_fix_only_from_300_to_499_without_429() {
        for (status, manual) in [
            (299, false),
            (300, true),
            (399, true),
            (400, true),
            (429, false),
            (499, true),
            (500, false),
        ] {
            let error = servarr_api::ApiError::ApiResponse {
                status,
                body: String::new(),
            };

            assert_eq!(
                matches!(error.retry_outlook(), RetryOutlook::NeedsManualFix),
                manual,
                "{status}"
            );
        }
    }

    #[tokio::test]
    async fn a_refused_reqwest_redirect_needs_a_manual_fix() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(
                wiremock::ResponseTemplate::new(302).insert_header("Location", "http://other/x"),
            )
            .mount(&server)
            .await;
        let client = servarr_api::HttpClient::new(&server.uri(), None).expect("client");

        let error = client
            .get::<serde_json::Value>("x")
            .await
            .expect_err("the redirect is refused");

        assert!(
            matches!(error.retry_outlook(), RetryOutlook::NeedsManualFix),
            "{error:?}"
        );
    }
}
