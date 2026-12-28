//! The admin account that the operator last applied to an app that needs the old password
//! to set a new one.

use super::*;
use crate::apply_error::apply_error;
use servarr_resources::common::metadata;

fn secret_name(app: &ServarrApp) -> String {
    servarr_resources::common::child_name(app, "applied-admin")
}

/// The Secret of the applied password, when it exists. A Secret that the app does not own is
/// an error, because its content is not from the operator.
async fn owned_secret(
    client: &Client,
    app: &ServarrApp,
    ns: &str,
) -> Result<Option<Secret>, Error> {
    let name = secret_name(app);
    let found = Api::<Secret>::namespaced(client.clone(), ns)
        .get_opt(&name)
        .await
        .map_err(Error::Kube)?;
    match found {
        Some(secret) if !rpc_password::is_owned_by(&secret, app) => {
            Err(Error::SecretNotOwned(name))
        }
        found => Ok(found),
    }
}

/// The password that the last pass applied, or `None` before the first one.
///
/// # Errors
///
/// The read fails, or the app does not own the Secret.
pub(super) async fn applied_password(
    client: &Client,
    app: &ServarrApp,
    ns: &str,
) -> Result<Option<String>, Error> {
    let Some(secret) = owned_secret(client, app, ns).await? else {
        return Ok(None);
    };
    let name = secret_name(app);
    secret
        .data
        .and_then(|mut data| data.remove("password"))
        .and_then(|bytes| String::from_utf8(bytes.0).ok())
        .map(Some)
        .ok_or(Error::SecretUnreadable(name))
}

/// Keep the applied password. The ServarrApp owns the Secret.
///
/// # Errors
///
/// The app does not own an existing Secret, or the API server refuses a request.
pub(super) async fn remember_password(
    client: &Client,
    app: &ServarrApp,
    ns: &str,
    password: &str,
) -> Result<(), Error> {
    let name = secret_name(app);
    owned_secret(client, app, ns).await?;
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

    fn stored(owner: &str) -> serde_json::Value {
        serde_json::json!({
            "apiVersion": "v1", "kind": "Secret",
            "metadata": {
                "name": "app-applied-admin",
                "ownerReferences": [{
                    "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
                    "name": "app", "uid": owner
                }]
            },
            "data": { "password": "b2xk" }
        })
    }

    fn missing() -> ResponseTemplate {
        ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "apiVersion": "v1", "kind": "Status", "status": "Failure",
            "reason": "NotFound", "code": 404, "message": "not found"
        }))
    }

    async fn serving(response: ResponseTemplate) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(SECRET))
            .respond_with(response)
            .mount(&server)
            .await;
        server
    }

    async fn read(response: ResponseTemplate) -> Result<Option<String>, ()> {
        let server = serving(response).await;
        applied_password(&client(&server).await, &app(), "test")
            .await
            .map_err(|_| ())
    }

    #[tokio::test]
    async fn a_stored_password_is_read_and_a_missing_secret_is_none() {
        let found = ResponseTemplate::new(200).set_body_json(stored("uid-app"));
        assert_eq!(read(found).await, Ok(Some("old".to_string())));
        assert_eq!(read(missing()).await, Ok(None));
        assert_eq!(read(ResponseTemplate::new(500)).await, Err(()));
    }

    #[tokio::test]
    async fn a_damaged_secret_is_an_error_and_not_an_empty_password() {
        for data in [
            serde_json::json!({}),
            serde_json::json!({ "password": "//4=" }),
        ] {
            let response = ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "apiVersion": "v1", "kind": "Secret",
                "metadata": {
                    "name": "app-applied-admin", "namespace": "test",
                    "ownerReferences": [{
                        "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
                        "name": "app", "uid": "uid-app", "controller": true
                    }]
                },
                "data": data
            }));
            assert!(read(response).await.is_err(), "{data}");
        }
    }

    #[tokio::test]
    async fn a_secret_of_another_owner_is_not_read_and_not_written() {
        let other = ResponseTemplate::new(200).set_body_json(stored("uid-other"));
        let server = serving(other).await;
        Mock::given(method("PATCH"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;
        let client = client(&server).await;
        let read = applied_password(&client, &app(), "test").await;
        assert!(matches!(read, Err(Error::SecretNotOwned(_))), "{read:?}");
        let write = remember_password(&client, &app(), "test", "new").await;
        assert!(matches!(write, Err(Error::SecretNotOwned(_))), "{write:?}");
    }

    #[tokio::test]
    async fn the_password_is_kept_in_a_secret_that_the_app_owns() {
        let server = serving(missing()).await;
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
        let body: serde_json::Value = serde_json::from_slice(&requests[1].body).expect("JSON");
        assert_eq!(body["stringData"]["password"], "new");
        assert_eq!(body["metadata"]["ownerReferences"][0]["uid"], "uid-app");
    }
}
