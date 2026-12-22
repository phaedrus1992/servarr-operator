use std::path::{Path, PathBuf};

use tracing::debug;

use crate::env::EnvError;

pub(super) const DEFAULT_WEBHOOK_PORT: u16 = 9443;

pub(super) const DEFAULT_TLS_DIR: &str = "/etc/webhook/tls";

/// Configuration for the webhook server.
#[derive(Clone, Debug)]
pub struct WebhookConfig {
    pub port: u16,
    pub(super) tls_cert: PathBuf,
    pub(super) tls_key: PathBuf,
}

impl WebhookConfig {
    /// Builds the webhook configuration from the environment.
    ///
    /// Every variable read here changes an availability posture, so a value that is set but
    /// unusable aborts startup rather than falling back (#732, #733). An unset variable still
    /// takes the default, which is the only case where the operator was given no instruction.
    ///
    /// The reason a fallback is wrong here is that it succeeds. A bad port leaves the API server
    /// with connection-refused on every admission call, under `failurePolicy: Fail`. A bad
    /// certificate path loads the chart's own certificate, so the webhook reports itself healthy
    /// and serves a certificate the operator never asked for.
    ///
    /// # Errors
    ///
    /// Returns an error when `WEBHOOK_PORT`, `WEBHOOK_TLS_DIR`, `WEBHOOK_TLS_CERT`, or
    /// `WEBHOOK_TLS_KEY` is set to a value the operator cannot use.
    pub fn from_env() -> Result<Self, EnvError> {
        let port = match crate::env::var_strict("WEBHOOK_PORT")? {
            Some(raw) => parse_webhook_port(&raw)?,
            None => DEFAULT_WEBHOOK_PORT,
        };
        debug!(port, "resolved webhook port");

        let tls_dir = crate::env::var_path("WEBHOOK_TLS_DIR")?
            .unwrap_or_else(|| Path::new(DEFAULT_TLS_DIR).to_path_buf());
        let tls_cert =
            crate::env::var_path("WEBHOOK_TLS_CERT")?.unwrap_or_else(|| tls_dir.join("tls.crt"));
        let tls_key =
            crate::env::var_path("WEBHOOK_TLS_KEY")?.unwrap_or_else(|| tls_dir.join("tls.key"));

        Ok(Self {
            port,
            tls_cert,
            tls_key,
        })
    }
}

/// Parses `WEBHOOK_PORT`, rejecting a value that binds a port the Service cannot reach.
fn parse_webhook_port(raw: &str) -> Result<u16, EnvError> {
    let port: u16 = raw
        .trim()
        .parse()
        .map_err(|_| EnvError::unusable("WEBHOOK_PORT", "expected a port number in 1..=65535."))?;
    // Port 0 parses as a valid `u16`, but it tells the OS to pick any free port. The Service
    // then routes to a port nothing listens on, and admission fails cluster-wide.
    if port == 0 {
        return Err(EnvError::unusable(
            "WEBHOOK_PORT",
            "0 binds a random port that the Service cannot route to; \
             expected a port number in 1..=65535.",
        ));
    }
    Ok(port)
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
