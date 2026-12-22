//! Servarr-family API-key resolution, shared by the read-only health probe and the
//! admin-credential sync (#525).
//!
//! Both `check_api_health` and `sync_admin_credentials` read the same `api-key` Secret in the
//! same reconcile pass for the *arr family and SABnzbd. Resolving it once here and sharing the
//! result removes the doubled K8s API GET, mirroring the `TransmissionAccess` pattern (#499).
//!
//! The resolver reads the Secret only; it does not build an API client. The consumers build
//! different client types per app (`ServarrClient` for Sonarr/Radarr/Lidarr/Prowlarr,
//! `SabnzbdClient` for SABnzbd, `SeerrClient` for Seerr) and call differently-named methods on
//! them, so the client build stays at each call site. The client build is a cheap, synchronous
//! object construction with no I/O, so sharing it would save nothing measurable.
//!
//! The two consumers also diverge on a missing `apiKeySecret`: the health probe skips itself,
//! credential sync falls back to an empty key for the *arr family and fails for SABnzbd/Seerr.
//! The resolver reports the absence (`api_key() == None`) rather than deciding it, so each
//! caller keeps its own policy (#525).

use kube::Client;
use servarr_crds::ServarrApp;

/// A Servarr-family API key resolved once per reconcile pass and shared between
/// `check_api_health` and `sync_admin_credentials` (#525).
#[derive(Debug)]
pub(crate) struct ServarrAccess {
    api_key: Option<String>,
    error: Option<AccessError>,
}

impl ServarrAccess {
    /// The resolved API key, or `None` when `spec.apiKeySecret` is unset. The callers apply
    /// their own policy to that case: the health probe skips itself, credential sync falls back
    /// to an empty key for the *arr family and fails for SABnzbd/Seerr.
    pub(super) fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref()
    }

    /// The tenant-safe and log-safe summaries of a failed Secret read, when one occurred.
    /// `check_api_health` logs the log-safe summary and puts the tenant-safe one into an
    /// `Unknown`/`SecretReadError` Condition; `sync_admin_credentials` puts the tenant-safe one
    /// into an `Unknown`/`ApiKeyReadError` Condition. Both summaries are precomputed here
    /// because `SecretError` does not derive `Clone`, so a caller cannot re-derive the summary
    /// it needs after the error has been moved.
    pub(super) fn secret_read_error(&self) -> Option<(&str, &str)> {
        self.error
            .as_ref()
            .map(|e| (e.public.as_str(), e.log.as_str()))
    }
}

/// The failure mode a shared Servarr API-key resolution can hit: the `api-key` Secret could not
/// be read (RBAC denial, missing key, apiserver timeout).
///
/// A client-build failure is deliberately not a variant here. The resolver reads the Secret and
/// stops; it does not build an API client, because the consumers build different client types
/// per app and call differently-named methods on them. Each consumer keeps its own client-build
/// failure handling — `sync_admin_credentials` folds it into its generic `SyncFailed` path,
/// `check_api_health` reports it as an `ApiError` — so neither needs a shared channel for it.
#[derive(Debug)]
struct AccessError {
    /// Tenant-safe summary, for a status Condition.
    public: String,
    /// Log-safe summary, for the operator log.
    log: String,
}

/// Resolve the `api-key` Secret for `app` once per reconcile. Mirrors
/// [`resolve_transmission_access`](super::transmission_access::resolve_transmission_access):
/// one Secret GET shared by every consumer in the pass, with the failure modes preserved so
/// each caller can still pick the Condition reason it needs (#525).
pub(super) async fn resolve_servarr_access(
    client: &Client,
    app: &ServarrApp,
    ns: &str,
) -> ServarrAccess {
    let Some(secret_name) = app.spec.api_key_secret.as_deref() else {
        return ServarrAccess {
            api_key: None,
            error: None,
        };
    };
    match servarr_api::read_secret_key(client, ns, secret_name, "api-key").await {
        Ok(key) => ServarrAccess {
            api_key: Some(key),
            error: None,
        },
        Err(e) => ServarrAccess {
            api_key: None,
            error: Some(AccessError {
                public: e.public_summary(),
                log: e.log_summary(),
            }),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutils::build_mock_client;
    use servarr_crds::{AppType, ServarrApp};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn make_test_app(name: &str, ns: &str, app_type: AppType) -> ServarrApp {
        let mut app = ServarrApp::new(name, Default::default());
        app.spec.app = app_type;
        app.metadata.namespace = Some(ns.into());
        app
    }

    #[tokio::test]
    async fn resolve_servarr_access_unset_secret_returns_none() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        // api_key_secret is None

        let access = resolve_servarr_access(&client, &app, "test").await;
        assert_eq!(access.api_key(), None);
        assert_eq!(access.secret_read_error(), None);
    }

    #[tokio::test]
    async fn resolve_servarr_access_secret_not_found_returns_error() {
        let mock_server = MockServer::start().await;
        let client = build_mock_client(&mock_server.uri()).await;

        let mut app = make_test_app("my-sonarr", "test", AppType::Sonarr);
        app.spec.api_key_secret = Some("missing-secret".to_string());

        // Mount a 404 response for the Secret GET
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/test/secrets/missing-secret"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&mock_server)
            .await;

        let access = resolve_servarr_access(&client, &app, "test").await;
        assert_eq!(access.api_key(), None);
        let (public, log) = access.secret_read_error().expect("expected an error");
        assert!(!public.is_empty(), "public summary must not be empty");
        assert!(!log.is_empty(), "log summary must not be empty");
    }
}
