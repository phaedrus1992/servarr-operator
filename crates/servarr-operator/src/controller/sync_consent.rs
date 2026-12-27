//! A sync reaches another namespace only when that namespace allows it (#1148).

use k8s_openapi::api::core::v1::Namespace;
use kube::{Api, Client};
use servarr_api::TenantSafeMessage;
use servarr_crds::Condition;
use tracing::warn;

/// The annotation on a `Namespace` that names the namespaces whose apps may sync it.
pub(super) const ALLOW_SYNC_FROM: &str = "servarr.dev/allow-sync-from";

/// Why an app of `source` must not sync `target`, or `None` when it may.
async fn refusal(client: &Client, source: &str, target: &str) -> Option<(&'static str, String)> {
    if source == target {
        return None;
    }
    match Api::<Namespace>::all(client.clone()).get(target).await {
        Ok(namespace) if allows(&namespace, source) => None,
        Ok(_) => Some((
            "NamespaceNotAllowed",
            format!(
                "Namespace {target} does not allow a sync from {source}. Add the annotation \
                 {ALLOW_SYNC_FROM}: {source} to namespace {target}"
            ),
        )),
        Err(error) => {
            warn!(%source, %target, %error, "cannot read the namespace of namespaceScope");
            let cause = match error {
                kube::Error::Api(status) => format!("HTTP {}", status.code),
                _ => "the API server did not answer".to_string(),
            };
            Some((
                "NamespaceCheckFailed",
                format!("Cannot read namespace {target} to check {ALLOW_SYNC_FROM}: {cause}"),
            ))
        }
    }
}

/// Whether the annotation of `namespace` names `source`. Commas separate the names.
fn allows(namespace: &Namespace, source: &str) -> bool {
    namespace
        .metadata
        .annotations
        .as_ref()
        .and_then(|annotations| annotations.get(ALLOW_SYNC_FROM))
        .is_some_and(|list| list.split(',').any(|name| name.trim() == source))
}

/// The failed condition of a sync that the target namespace does not allow.
pub(super) async fn refused(
    client: &Client,
    source: &str,
    target: &str,
    condition_type: &str,
) -> Option<Condition> {
    let (reason, message) = refusal(client, source, target).await?;
    Some(Condition::fail(
        condition_type,
        reason,
        TenantSafeMessage::new(message),
        &super::chrono_now(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn reason(annotation: Option<&str>, status: u16) -> Option<&'static str> {
        let server = MockServer::start().await;
        let body = serde_json::json!({
            "apiVersion": "v1", "kind": "Namespace",
            "metadata": {
                "name": "media",
                "annotations": annotation.map(|v| serde_json::json!({ ALLOW_SYNC_FROM: v })),
            },
        });
        Mock::given(method("GET"))
            .and(path("/api/v1/namespaces/media"))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .mount(&server)
            .await;
        let config = kube::Config::new(server.uri().parse().expect("mock server URI"));
        let client = Client::try_from(config).expect("client");
        refusal(&client, "infra", "media").await.map(|r| r.0)
    }

    #[tokio::test]
    async fn only_a_namespace_that_names_the_source_allows_the_sync() {
        assert_eq!(reason(Some("infra"), 200).await, None);
        assert_eq!(reason(Some("tools, infra"), 200).await, None);
        for refused in [None, Some(""), Some("infra2"), Some("*")] {
            assert_eq!(
                reason(refused, 200).await,
                Some("NamespaceNotAllowed"),
                "{refused:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_namespace_that_cannot_be_read_refuses_the_sync() {
        assert_eq!(
            reason(Some("infra"), 403).await,
            Some("NamespaceCheckFailed")
        );
    }

    #[tokio::test]
    async fn a_sync_of_the_own_namespace_reads_nothing() {
        let config = kube::Config::new("http://127.0.0.1:1".parse().expect("URI"));
        let client = Client::try_from(config).expect("client");
        assert!(refusal(&client, "media", "media").await.is_none());
    }
}
