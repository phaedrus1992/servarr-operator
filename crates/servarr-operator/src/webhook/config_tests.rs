use std::path::Path;

use super::*;

/// Clears every variable this config reads, so one test's value cannot leak into another.
fn with_clean_env<T>(overrides: Vec<(&str, Option<&str>)>, body: impl FnOnce() -> T) -> T {
    let mut vars: Vec<(&str, Option<&str>)> = vec![
        ("WEBHOOK_PORT", None),
        ("WEBHOOK_TLS_DIR", None),
        ("WEBHOOK_TLS_CERT", None),
        ("WEBHOOK_TLS_KEY", None),
    ];
    vars.retain(|(key, _)| !overrides.iter().any(|(other, _)| other == key));
    vars.extend(overrides);
    temp_env::with_vars(vars, body)
}

#[test]
fn port_falls_back_to_the_default_when_unset() {
    with_clean_env(vec![], || {
        assert_eq!(
            WebhookConfig::from_env().unwrap().port,
            DEFAULT_WEBHOOK_PORT
        );
    });
}

#[test]
fn port_uses_an_explicit_value() {
    with_clean_env(vec![("WEBHOOK_PORT", Some("8443"))], || {
        assert_eq!(WebhookConfig::from_env().unwrap().port, 8443);
    });
}

/// #732: the Service's `targetPort` follows the intended port. Falling back to 9443 makes the
/// API server get connection-refused on every admission call, and `failurePolicy: Fail` then
/// rejects every `ServarrApp` write in the cluster.
#[test]
fn port_is_fatal_when_unparseable() {
    with_clean_env(vec![("WEBHOOK_PORT", Some("not-a-port"))], || {
        let error = WebhookConfig::from_env()
            .expect_err("an unparseable port must not silently become 9443");
        assert!(error.to_string().contains("WEBHOOK_PORT"));
    });
}

#[test]
fn port_zero_is_fatal() {
    for value in ["0", " 0 "] {
        with_clean_env(vec![("WEBHOOK_PORT", Some(value))], || {
            assert!(
                WebhookConfig::from_env().is_err(),
                "{value} must not bind a random port"
            );
        });
    }
}

#[test]
#[cfg(unix)]
fn port_is_fatal_when_not_valid_utf8() {
    use std::os::unix::ffi::OsStringExt;
    let raw = std::ffi::OsString::from_vec(vec![0x39, 0x80, 0x34]);
    temp_env::with_var("WEBHOOK_PORT", Some(raw), || {
        assert!(WebhookConfig::from_env().is_err());
    });
}

#[test]
fn tls_paths_derive_from_the_tls_dir() {
    with_clean_env(vec![("WEBHOOK_TLS_DIR", Some("/custom/tls"))], || {
        let config = WebhookConfig::from_env().unwrap();
        assert_eq!(config.tls_cert, Path::new("/custom/tls/tls.crt"));
        assert_eq!(config.tls_key, Path::new("/custom/tls/tls.key"));
    });
}

#[test]
fn tls_paths_fall_back_to_the_chart_mount_when_unset() {
    with_clean_env(vec![], || {
        let config = WebhookConfig::from_env().unwrap();
        assert_eq!(config.tls_cert, Path::new(DEFAULT_TLS_DIR).join("tls.crt"));
        assert_eq!(config.tls_key, Path::new(DEFAULT_TLS_DIR).join("tls.key"));
    });
}

#[test]
fn an_explicit_tls_cert_beats_the_tls_dir() {
    with_clean_env(
        vec![
            ("WEBHOOK_TLS_DIR", Some("/custom/tls")),
            ("WEBHOOK_TLS_CERT", Some("/issued/cert.pem")),
        ],
        || {
            let config = WebhookConfig::from_env().unwrap();
            assert_eq!(config.tls_cert, Path::new("/issued/cert.pem"));
            assert_eq!(config.tls_key, Path::new("/custom/tls/tls.key"));
        },
    );
}

/// #733: the chart mounts a valid certificate at the default path, so falling back means the
/// webhook starts and serves a certificate the operator was never asked to serve.
#[test]
fn an_empty_tls_path_is_fatal() {
    for key in ["WEBHOOK_TLS_DIR", "WEBHOOK_TLS_CERT", "WEBHOOK_TLS_KEY"] {
        with_clean_env(vec![(key, Some(""))], || {
            let error = WebhookConfig::from_env()
                .expect_err("an empty path must not fall back to the default certificate");
            assert!(error.to_string().contains(key), "{key}");
        });
    }
}

proptest::proptest! {
    /// Every port the OS can actually route to round-trips, with or without surrounding
    /// whitespace. The example test covers 8443 only.
    #[test]
    fn parse_webhook_port_round_trips_every_routable_port(port in 1u16..=u16::MAX) {
        proptest::prop_assert_eq!(parse_webhook_port(&port.to_string())?, port);
        proptest::prop_assert_eq!(parse_webhook_port(&format!("  {port}\t"))?, port);
    }

    /// The parser never yields 0. A random port the Service cannot route to is the one
    /// outcome that breaks admission cluster-wide, so it must be unreachable for any input.
    #[test]
    fn parse_webhook_port_never_yields_zero(raw in "[^\u{0}]{0,12}") {
        if let Ok(port) = parse_webhook_port(&raw) {
            proptest::prop_assert_ne!(port, 0, "{:?} must not bind a random port", raw);
        }
    }

    /// Anything outside `1..=65535` is refused, and the message always names the variable.
    #[test]
    fn parse_webhook_port_refuses_every_out_of_range_number(value in 65536u32..=u32::MAX) {
        let error = parse_webhook_port(&value.to_string())
            .expect_err("a number above 65535 is not a port");
        proptest::prop_assert!(error.to_string().contains("WEBHOOK_PORT"));
    }
}

/// A path is `OsString`-shaped. A non-UTF-8 path must work, not warn and fall back.
#[test]
#[cfg(unix)]
fn a_tls_path_that_is_not_valid_utf8_still_works() {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let raw = std::ffi::OsString::from_vec(vec![b'/', 0x80, b'c']);
    let cleared: [(&str, Option<&str>); 3] = [
        ("WEBHOOK_PORT", None),
        ("WEBHOOK_TLS_DIR", None),
        ("WEBHOOK_TLS_KEY", None),
    ];
    temp_env::with_vars(cleared, || {
        temp_env::with_var("WEBHOOK_TLS_CERT", Some(raw.clone()), || {
            let config =
                WebhookConfig::from_env().expect("a non-UTF-8 path is a legal path on Unix");
            assert_eq!(config.tls_cert.as_os_str().as_bytes(), raw.as_bytes());
        });
    });
}
