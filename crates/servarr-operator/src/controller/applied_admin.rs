//! The admin account that the operator last applied to an app that needs the old password
//! to set a new one.

use super::*;
use crate::apply_error::apply_error;
use servarr_resources::common::metadata;

fn secret_name(app: &ServarrApp) -> String {
    servarr_resources::common::child_name(app, "applied-admin")
}

/// The password that the last pass applied, or `None` before the first one.
///
/// # Errors
///
/// A Secret that exists and cannot be read.
pub(super) async fn applied_password(
    client: &Client,
    app: &ServarrApp,
    ns: &str,
) -> Result<Option<String>, servarr_api::SecretError> {
    match servarr_api::read_secret_key(client, ns, &secret_name(app), "password").await {
        Ok(password) => Ok(Some(password)),
        Err(servarr_api::SecretError::Kube(e)) if servarr_api::k8s::is_kube_not_found(&e) => {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// Keep the applied password. The ServarrApp owns the Secret.
///
/// # Errors
///
/// The API server refuses the write.
pub(super) async fn remember_password(
    client: &Client,
    app: &ServarrApp,
    ns: &str,
    password: &str,
) -> Result<(), Error> {
    let name = secret_name(app);
    let secret = Secret {
        metadata: metadata(app, "applied-admin"),
        string_data: Some(std::collections::BTreeMap::from([(
            "password".to_string(),
            password.to_string(),
        )])),
        ..Default::default()
    };
    Api::<Secret>::namespaced(client.clone(), ns)
        .patch(
            &name,
            &PatchParams::apply(FIELD_MANAGER).force(),
            &Patch::Apply(&secret),
        )
        .await
        .map_err(apply_error(format!("Secret {name}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const SECRET: &str = "/api/v1/namespaces/test/secrets/app-applied-admin";

    fn app() -> ServarrApp {
        serde_json::from_value(serde_json::json!({
            "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
            "metadata": { "name": "app", "namespace": "test", "uid": "uid-app" },
            "spec": { "app": "Jellyfin" }
        }))
        .expect("app")
    }

    async fn client(server: &MockServer) -> Client {
        let config = kube::Config::new(server.uri().parse().expect("mock server URI"));
        Client::try_from(config).expect("client")
    }

    async fn read_answering(response: ResponseTemplate) -> Result<Option<String>, ()> {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(SECRET))
            .respond_with(response)
            .mount(&server)
            .await;
        applied_password(&client(&server).await, &app(), "test")
            .await
            .map_err(|_| ())
    }

    #[tokio::test]
    async fn a_stored_password_is_read_and_a_missing_secret_is_none() {
        let stored = serde_json::json!({
            "apiVersion": "v1", "kind": "Secret",
            "metadata": { "name": "app-applied-admin" },
            "data": { "password": "b2xk" }
        });
        let found = read_answering(ResponseTemplate::new(200).set_body_json(stored)).await;
        assert_eq!(found, Ok(Some("old".to_string())));
        let missing = serde_json::json!({
            "apiVersion": "v1", "kind": "Status", "status": "Failure",
            "reason": "NotFound", "code": 404, "message": "not found"
        });
        let none = read_answering(ResponseTemplate::new(404).set_body_json(missing)).await;
        assert_eq!(none, Ok(None));
        assert_eq!(read_answering(ResponseTemplate::new(500)).await, Err(()));
    }

    #[tokio::test]
    async fn the_password_is_kept_in_a_secret_that_the_app_owns() {
        let server = MockServer::start().await;
        let answer = serde_json::json!({
            "apiVersion": "v1", "kind": "Secret",
            "metadata": { "name": "app-applied-admin" }
        });
        Mock::given(method("PATCH"))
            .and(path(SECRET))
            .respond_with(ResponseTemplate::new(200).set_body_json(answer))
            .expect(1)
            .mount(&server)
            .await;
        remember_password(&client(&server).await, &app(), "test", "new")
            .await
            .expect("keep the password");
        let requests = server.received_requests().await.expect("requests");
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).expect("JSON");
        assert_eq!(body["stringData"]["password"], "new");
        assert_eq!(body["metadata"]["ownerReferences"][0]["uid"], "uid-app");
    }
}
