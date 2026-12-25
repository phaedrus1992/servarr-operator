mod admission;
mod config;
mod validation;

pub use config::WebhookConfig;
pub(crate) use validation::check_nfs_spec;

use admission::{WebhookState, validate_handler};

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::routing::post;
use axum_server::tls_rustls::RustlsConfig;
use tracing::info;

/// Start the validating webhook server.
///
/// Listens for AdmissionReview payloads on `POST /validate-servarrapp` and
/// `POST /validate-mediastack`.
/// Serves TLS using the cert/key at `config.tls_cert` / `config.tls_key`
/// (defaults: `/etc/webhook/tls/tls.crt` and `/etc/webhook/tls/tls.key`).
/// Override paths via `WEBHOOK_TLS_CERT`, `WEBHOOK_TLS_KEY`, or `WEBHOOK_TLS_DIR`.
/// Set `WEBHOOK_PORT` to override the default port 9443.
pub async fn run(client: kube::Client, config: WebhookConfig) -> anyhow::Result<()> {
    let state = Arc::new(WebhookState { client });
    let app = Router::new()
        .route("/validate-servarrapp", post(validate_handler))
        .route("/validate-mediastack", post(validate_handler))
        .with_state(state);

    let addr = SocketAddr::from(([0, 0, 0, 0], config.port));
    info!(%addr, cert = %config.tls_cert.display(), "starting webhook server (TLS)");

    let tls = RustlsConfig::from_pem_file(&config.tls_cert, &config.tls_key)
        .await
        .map_err(|e| {
            anyhow::anyhow!(
                "failed to load webhook TLS cert {:?} / key {:?}: {e}",
                config.tls_cert,
                config.tls_key
            )
        })?;

    axum_server::bind_rustls(addr, tls)
        .serve(app.into_make_service())
        .await?;
    Ok(())
}
