use k8s_openapi::api::core::v1::Secret;
use kube::Client;
use kube::api::Api;

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("Kubernetes API error: {0}")]
    Kube(#[from] kube::Error),
    #[error("Secret {name} has no data")]
    NoData { name: String },
    #[error("Key {key} not found in secret {name}")]
    KeyNotFound { name: String, key: String },
    #[error("Value for key {key} in secret {name} is not valid UTF-8")]
    InvalidUtf8 { name: String, key: String },
    #[error("Value for key {key} in secret {name} is empty")]
    EmptyValue { name: String, key: String },
}

impl SecretError {
    /// Returns a log-safe summary. The `Kube` variant delegates to [`kube_err_summary`]; the
    /// other variants already only carry curated secret/key names, never external response
    /// content, so their `Display` is safe as-is.
    pub fn log_summary(&self) -> String {
        match self {
            Self::Kube(e) => kube_err_summary(e),
            other => other.to_string(),
        }
    }

    /// Returns a tenant-safe summary. The `Kube` variant delegates to
    /// [`kube_err_public_summary`]; the other variants are safe as-is (see [`Self::log_summary`]).
    pub fn public_summary(&self) -> String {
        match self {
            Self::Kube(e) => kube_err_public_summary(e),
            other => other.to_string(),
        }
    }
}

/// Returns a log-safe summary of a `kube::Error` that excludes the API server's free-text
/// message/reason, keeping only the HTTP status code when available.
///
/// `kube::Error::Api`'s `Status` can carry arbitrary API-server detail in `message`/`reason`
/// (resource names, RBAC denial text) — lower sensitivity than an upstream *arr app's response
/// body, but still infra detail that shouldn't land verbatim in a tenant-visible Condition. Every
/// other variant's `Display` is passed through unchanged: `kube::Error` gains variants across
/// minor versions, so matching a wildcard here keeps this function correct without needing to
/// track kube's variant list release to release.
///
/// **This is a log-only guarantee, not a tenant-facing one.** Several non-`Api` variants can
/// carry detail as sensitive as an API-server message: `Auth` (an exec-plugin credential failure
/// can carry a bearer token in the plugin's stdout; `kube_err_summary` logs only the program name
/// and exit status for the exec failure), `Service`/`HyperError` (the API-server
/// endpoint URL and TLS subject/SAN), `InferConfig`/`InferKubeconfig` (kubeconfig file paths and
/// cluster URLs), and `SerdeError` (fragments of the raw API response body). For any caller whose
/// output reaches a tenant (admission rejection messages, status Conditions, Events), use
/// [`kube_err_public_summary`] instead.
pub fn kube_err_summary(e: &kube::Error) -> String {
    match e {
        kube::Error::Api(status) => format!("Kubernetes API error (status: {})", status.code),
        // The exec failure's Display prints the plugin's stdout and stderr, which can hold a token.
        kube::Error::Auth(kube::client::AuthError::AuthExecRun { cmd, out }) => {
            format!(
                "Kubernetes auth exec '{cmd}' failed with status {}",
                out.status
            )
        }
        // Operator log only — never tenant-visible. TenantSafeMessage routes through
        // kube_err_public_summary, which collapses non-Api variants to a generic string.
        other => other.to_string(),
    }
}

/// Returns a tenant-safe summary of a `kube::Error`, for surfaces a tenant can read (admission
/// rejection messages, status Conditions, Events). Stricter than [`kube_err_summary`]: only the
/// `Api` variant's HTTP status code is exposed, and every other variant collapses to a fixed
/// generic string with no `Display` passthrough at all, since several non-`Api` variants can
/// carry secrets or infra endpoint detail (see `kube_err_summary`'s docs).
pub fn kube_err_public_summary(e: &kube::Error) -> String {
    let class = match e {
        kube::Error::Api(_) => return kube_err_summary(e),
        kube::Error::Auth(_) => "Kubernetes client authentication error",
        kube::Error::SerdeError(_) => "Kubernetes response decode error",
        kube::Error::Service(source) if is_timeout(source.as_ref()) => {
            "Kubernetes request timed out"
        }
        kube::Error::Service(_) | kube::Error::HyperError(_) => "Kubernetes connection error",
        _ => "Kubernetes client error",
    };
    class.to_string()
}

/// True when a cause in the chain reports a timeout.
fn is_timeout(error: &(dyn std::error::Error + 'static)) -> bool {
    std::iter::successors(Some(error), |e| e.source()).any(|e| {
        let text = e.to_string().to_ascii_lowercase();
        text.contains("timed out") || text.contains("timeout") || text.contains("elapsed")
    })
}

/// Returns `true` when `e` means the API server reports the object as not found.
///
/// Checks `status.code == 404` **or** [`kube::core::Status::is_not_found`]. Neither alone is
/// enough: `kube-core`'s `is_not_found()` is effectively `reason == "NotFound"` — its
/// `code == 404` fallback only fires when `reason` isn't one of the library's known reason
/// strings, which "NotFound" always is, so a `Status` carrying `code: 404` with no `reason` set
/// (the plain, code-only case this predicate always matched, and what this crate's own error
/// paths and test doubles construct) would stop matching if this delegated to `is_not_found()`
/// alone. Checking `code == 404` directly keeps that case working; `is_not_found()` on top
/// additionally catches a `Status` that carries the reason but not the numeric code.
///
/// Shared low-level predicate: `servarr-operator`'s finalizer-cleanup path
/// (`ClassifyCleanupSeverity`) and its ordinary reconcile-path get-or-create/optional-skip
/// checks both need "was this not-found", but only the cleanup path also needs the
/// Terminal/Transient retry duality built on top of it. This function is the shared core; each
/// caller decides what a not-found result *means* for its own control flow.
pub fn is_kube_not_found(e: &kube::Error) -> bool {
    matches!(e, kube::Error::Api(status) if status.code == 404 || status.is_not_found())
}

/// Returns `true` when `e` means the request was rejected for who's asking, not what's asked --
/// a `401`/`403` API response, or a `kube::Error::Auth` (credential/exec-plugin) failure that
/// never even reached the API server to get a status code. Neither self-resolves on retry the
/// way a 5xx/network blip can; both need a human to fix a credential or RBAC grant.
///
/// Shared low-level predicate: `servarr-operator`'s orphan-cleanup PVC-detach path
/// (`DetachFailureCause`) and its finalizer-cleanup path (`ClassifyCleanupSeverity`'s
/// `RetryOutlook`) both need this exact "is this a permission problem" check, on top of which
/// each caller builds its own richer classification (the finalizer-cleanup path also treats
/// several deterministic non-`Api` variants -- `SerdeError`, `BuildRequest`, TLS/kubeconfig
/// setup, API discovery -- as needing a manual fix; the PVC-detach path doesn't, since a simple
/// PATCH call realistically only ever produces an `Api` or `Auth` error).
pub fn is_kube_permission_denied(e: &kube::Error) -> bool {
    matches!(e, kube::Error::Api(status) if status.code == 401 || status.code == 403)
        || matches!(e, kube::Error::Auth(_))
}

/// Read a single key from a Kubernetes Secret.
///
/// The value is returned as a decoded UTF-8 string (Kubernetes stores
/// Secret data as base64-encoded bytes, but the kube client decodes
/// the base64 automatically).
pub async fn read_secret_key(
    client: &Client,
    namespace: &str,
    secret_name: &str,
    key: &str,
) -> Result<String, SecretError> {
    let [value] = read_secret_keys(client, namespace, secret_name, [key]).await?;
    Ok(value)
}

const API_KEY_ENTRY: &str = "api-key";

/// Read several keys of one Secret with one request, so all values come from one version.
///
/// # Errors
///
/// The errors of [`read_secret_key`], for the first key that fails.
pub async fn read_secret_keys<const N: usize>(
    client: &Client,
    namespace: &str,
    secret_name: &str,
    keys: [&str; N],
) -> Result<[String; N], SecretError> {
    let api = Api::<Secret>::namespaced(client.clone(), namespace);
    let secret = api.get(secret_name).await?;

    let data = secret.data.ok_or_else(|| SecretError::NoData {
        name: secret_name.to_string(),
    })?;

    let mut values = [const { String::new() }; N];
    for (value, key) in values.iter_mut().zip(keys) {
        let bytes = data.get(key).ok_or_else(|| SecretError::KeyNotFound {
            name: secret_name.to_string(),
            key: key.to_string(),
        })?;
        *value = String::from_utf8(bytes.0.clone()).map_err(|_| SecretError::InvalidUtf8 {
            name: secret_name.to_string(),
            key: key.to_string(),
        })?;
        // A Secret that is made from a file often ends with a line break, which an HTTP
        // header cannot hold. A password keeps each byte.
        if key == API_KEY_ENTRY {
            let kept = value.trim_end_matches(['\r', '\n']).len();
            if kept < value.len() {
                tracing::debug!(secret = secret_name, "dropped the line break after api-key");
                value.truncate(kept);
            }
        }
        if value.trim().is_empty() {
            return Err(SecretError::EmptyValue {
                name: secret_name.to_string(),
                key: key.to_string(),
            });
        }
    }
    Ok(values)
}

#[cfg(test)]
mod tests;
