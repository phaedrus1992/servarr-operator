use super::*;
use crate::test_support::{SEED_TOKEN, is_tenant_safe_charset};
use proptest::prelude::*;

/// A `kube::Error::Api` whose `Status` message/reason carry `seed`, the way a
/// real API-server message would (RBAC denial text, resource names).
fn api_error_with_seeded_status(code: u16, seed: &str) -> kube::Error {
    kube::Error::Api(Box::new(kube::core::Status {
        code,
        message: format!("secrets \"{seed}\" is forbidden: User cannot get"),
        reason: format!("Forbidden: {seed}"),
        ..Default::default()
    }))
}

#[test]
fn log_summary_kube_variant_drops_message_keeps_status_code() {
    let status = kube::core::Status {
        code: 403,
        message: "secrets \"super-secret-name\" is forbidden: User cannot get".to_string(),
        reason: "Forbidden".to_string(),
        ..Default::default()
    };
    let err = SecretError::Kube(kube::Error::Api(Box::new(status)));
    let summary = err.log_summary();
    assert!(
        summary.contains("403"),
        "summary should keep the status code: {summary}"
    );
    assert!(
        !summary.contains("super-secret-name"),
        "summary must not leak the raw API server message: {summary}"
    );
}

#[test]
fn log_summary_no_data_passes_through_unchanged() {
    let err = SecretError::NoData {
        name: "my-secret".to_string(),
    };
    assert_eq!(err.log_summary(), err.to_string());
}

#[test]
fn log_summary_key_not_found_passes_through_unchanged() {
    let err = SecretError::KeyNotFound {
        name: "my-secret".to_string(),
        key: "api-key".to_string(),
    };
    assert_eq!(err.log_summary(), err.to_string());
    assert!(err.log_summary().contains("my-secret"));
}

#[test]
fn log_summary_invalid_utf8_passes_through_unchanged() {
    let err = SecretError::InvalidUtf8 {
        name: "my-secret".to_string(),
        key: "api-key".to_string(),
    };
    assert_eq!(err.log_summary(), err.to_string());
}

#[test]
fn kube_err_summary_preserves_display_for_non_api_variants() {
    // `kube_err_summary` is a log-only guarantee: the wildcard arm keeps non-`Api` variants'
    // `Display` unchanged rather than tracking kube's variant list release to release. Some
    // of those variants (Auth, Service, InferConfig, SerdeError, ...) can carry detail as
    // sensitive as an API-server message — callers whose output reaches a tenant must use
    // `kube_err_public_summary` instead.
    let err = kube::Error::LinesCodecMaxLineLengthExceeded;
    let summary = kube_err_summary(&err);
    assert_eq!(summary, err.to_string());
}

#[test]
fn kube_err_public_summary_keeps_status_code_for_api_variant() {
    let status = kube::core::Status {
        code: 403,
        message: "secrets \"super-secret-name\" is forbidden: User cannot get".to_string(),
        reason: "Forbidden".to_string(),
        ..Default::default()
    };
    let err = kube::Error::Api(Box::new(status));
    let summary = kube_err_public_summary(&err);
    assert!(
        summary.contains("403"),
        "summary should keep the status code: {summary}"
    );
    assert!(
        !summary.contains("super-secret-name"),
        "summary must not leak the raw API server message: {summary}"
    );
}

#[test]
fn kube_err_public_summary_collapses_non_api_variants_with_no_display_passthrough() {
    // Unlike `kube_err_summary`, the tenant-facing summary must not pass through any
    // variant's `Display` — several non-`Api` variants (Auth, Service, InferConfig,
    // SerdeError) can carry secrets or infra endpoint detail.
    let err = kube::Error::LinesCodecMaxLineLengthExceeded;
    let summary = kube_err_public_summary(&err);
    assert_ne!(summary, err.to_string());
}

#[test]
fn a_service_error_says_timeout_or_connection_and_no_detail() {
    let timed_out = kube::Error::Service("request to https://10.0.0.1 timed out".into());
    let refused = kube::Error::Service("connect to https://10.0.0.1 refused".into());
    assert_eq!(
        kube_err_public_summary(&timed_out),
        "Kubernetes request timed out"
    );
    assert_eq!(
        kube_err_public_summary(&refused),
        "Kubernetes connection error"
    );
}

#[test]
fn public_summary_kube_variant_drops_message_keeps_status_code() {
    let status = kube::core::Status {
        code: 403,
        message: "secrets \"super-secret-name\" is forbidden: User cannot get".to_string(),
        reason: "Forbidden".to_string(),
        ..Default::default()
    };
    let err = SecretError::Kube(kube::Error::Api(Box::new(status)));
    let summary = err.public_summary();
    assert!(
        summary.contains("403"),
        "summary should keep the status code: {summary}"
    );
    assert!(
        !summary.contains("super-secret-name"),
        "summary must not leak the raw API server message: {summary}"
    );
}

#[test]
fn public_summary_non_kube_variant_passes_through_unchanged() {
    let err = SecretError::NoData {
        name: "my-secret".to_string(),
    };
    assert_eq!(err.public_summary(), err.to_string());
}

proptest! {
    // The tenant-safe kube summary must keep the HTTP status code but never
    // reproduce the API server's free-text message/reason, which can carry
    // resource names and RBAC denial text.
    #[test]
    fn kube_err_public_summary_keeps_status_code_and_hides_seeded_message(
        code in any::<u16>(),
        seed in any::<String>(),
    ) {
        let seed = format!("{SEED_TOKEN}{seed}");
        let err = api_error_with_seeded_status(code, &seed);
        let summary = kube_err_public_summary(&err);
        prop_assert!(
            summary.contains(&code.to_string()),
            "status code must be preserved: {summary}"
        );
        prop_assert!(
            !summary.contains(&seed),
            "seeded API-server message leaked into summary: {summary}"
        );
        prop_assert!(is_tenant_safe_charset(&summary));
    }

    // `SecretError::public_summary` routes the `Kube` variant through
    // `kube_err_public_summary`: the seeded API-server message must not leak
    // while the status code is preserved.
    #[test]
    fn secret_error_public_summary_kube_variant_hides_seeded_message(
        code in any::<u16>(),
        seed in any::<String>(),
    ) {
        let seed = format!("{SEED_TOKEN}{seed}");
        let err = SecretError::Kube(api_error_with_seeded_status(code, &seed));
        let summary = err.public_summary();
        prop_assert!(summary.contains(&code.to_string()));
        prop_assert!(
            !summary.contains(&seed),
            "seeded API-server message leaked into summary: {summary}"
        );
        prop_assert!(is_tenant_safe_charset(&summary));
    }

    // The non-`Kube` `SecretError` variants carry only curated secret/key names
    // (operator-supplied, never external response content), so `public_summary`
    // passes their `Display` through unchanged — the summary is exactly the
    // curated name/key wrapped in the fixed format string, and nothing else can
    // be smuggled in alongside. Names/keys are constrained to the charset the
    // real K8s objects allow, matching how these variants are actually produced.
    #[test]
    fn secret_error_public_summary_non_kube_variants_pass_through_unchanged(
        name in "[a-z0-9._-]{1,32}",
        key in "[a-zA-Z0-9._-]{1,32}",
    ) {
        let errs = [
            SecretError::NoData {
                name: name.clone(),
            },
            SecretError::KeyNotFound {
                name: name.clone(),
                key: key.clone(),
            },
            SecretError::InvalidUtf8 {
                name: name.clone(),
                key: key.clone(),
            },
        ];
        for err in errs {
            let summary = err.public_summary();
            prop_assert!(summary == err.to_string());
            prop_assert!(
                summary.contains(&name),
                "curated secret name must be exposed: {summary}"
            );
            prop_assert!(is_tenant_safe_charset(&summary));
        }
    }
}

// Every non-`Api` kube error variant must collapse to the fixed generic
// string, even the ones carrying detail as sensitive as an API-server
// message: `SerdeError` fragments the raw response body, `Auth` exec
// failures embed the plugin stdout and stderr, and `LinesCodecMaxLineLengthExceeded`
// is a unit variant. The seed reaches each error's content, so a regression
// to `Display` passthrough would leak it and fail the assertion. The output
// is constant, so a single fixed seed exercises the same collapse guarantee
// the property loop would.
#[test]
fn is_kube_not_found_true_for_404_api_error() {
    let err = kube::Error::Api(Box::new(kube::core::Status {
        code: 404,
        ..Default::default()
    }));
    assert!(is_kube_not_found(&err));
}

#[test]
fn is_kube_not_found_false_for_non_404_api_error() {
    for code in [400, 403, 409, 500, 503] {
        let err = kube::Error::Api(Box::new(kube::core::Status {
            code,
            ..Default::default()
        }));
        assert!(
            !is_kube_not_found(&err),
            "status {code} must not be treated as not-found"
        );
    }
}

#[test]
fn is_kube_not_found_false_for_non_api_variant() {
    assert!(!is_kube_not_found(
        &kube::Error::LinesCodecMaxLineLengthExceeded
    ));
}

#[test]
fn is_kube_not_found_true_for_reason_only_not_found_with_no_404_code() {
    // A Status can carry reason == "NotFound" without the numeric code set (code is
    // suggested, not guaranteed) — this must still count as not-found.
    let err = kube::Error::Api(Box::new(kube::core::Status {
        code: 0,
        reason: "NotFound".to_string(),
        ..Default::default()
    }));
    assert!(is_kube_not_found(&err));
}

#[test]
fn is_kube_permission_denied_true_for_401_and_403() {
    for code in [401, 403] {
        let err = kube::Error::Api(Box::new(kube::core::Status {
            code,
            ..Default::default()
        }));
        assert!(
            is_kube_permission_denied(&err),
            "status {code} should be treated as permission-denied"
        );
    }
}

#[test]
fn is_kube_permission_denied_false_for_other_status_codes() {
    for code in [400, 404, 409, 500, 503] {
        let err = kube::Error::Api(Box::new(kube::core::Status {
            code,
            ..Default::default()
        }));
        assert!(
            !is_kube_permission_denied(&err),
            "status {code} must not be treated as permission-denied"
        );
    }
}

#[test]
fn is_kube_permission_denied_true_for_auth_variant() {
    let err = kube::Error::Auth(kube::client::AuthError::AuthExecRun {
        cmd: "kubectl".into(),
        out: Box::new(std::process::Output {
            status: std::process::ExitStatus::default(),
            stdout: Vec::new(),
            stderr: Vec::new(),
        }),
    });
    assert!(is_kube_permission_denied(&err));
}

#[test]
fn kube_err_summary_omits_auth_exec_output() {
    let seed = SEED_TOKEN;
    let err = kube::Error::Auth(kube::client::AuthError::AuthExecRun {
        cmd: "kubectl".into(),
        out: Box::new(std::process::Output {
            status: std::process::ExitStatus::default(),
            stdout: seed.as_bytes().to_vec(),
            stderr: seed.as_bytes().to_vec(),
        }),
    });
    let summary = kube_err_summary(&err);
    assert!(summary.contains("kubectl"));
    assert!(!summary.contains(seed));
}

#[test]
fn kube_err_public_summary_collapses_non_api_variants() {
    let seed = SEED_TOKEN;
    // A NUL byte is never valid JSON, so the parse always fails and the
    // resulting serde error carries only position info.
    let serde_err = serde_json::from_str::<serde_json::Value>(&format!("{seed}\u{0}"))
        .expect_err("NUL is never valid JSON");
    let errs = vec![
        kube::Error::SerdeError(serde_err),
        kube::Error::LinesCodecMaxLineLengthExceeded,
        kube::Error::Auth(kube::client::AuthError::AuthExecRun {
            cmd: format!("kubectl --token={seed}"),
            out: Box::new(std::process::Output {
                status: std::process::ExitStatus::default(),
                stdout: seed.as_bytes().to_vec(),
                stderr: Vec::new(),
            }),
        }),
    ];
    let classes = [
        "Kubernetes response decode error",
        "Kubernetes client error",
        "Kubernetes client authentication error",
    ];
    for (err, class) in errs.into_iter().zip(classes) {
        let summary = kube_err_public_summary(&err);
        assert_eq!(summary, class);
        assert!(!summary.contains(seed));
        assert!(is_tenant_safe_charset(&summary));
    }
}

#[tokio::test]
async fn read_secret_key_rejects_non_utf8_value() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    // "/w==" is base64 for the single byte 0xFF, which is not valid UTF-8.
    let body = serde_json::json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": {"name": "my-secret", "namespace": "ns"},
        "data": {"password": "/w=="},
    });
    Mock::given(method("GET"))
        .and(path("/api/v1/namespaces/ns/secrets/my-secret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&server)
        .await;
    let config = kube::Config::new(
        server
            .uri()
            .parse()
            .expect("mock server URI is a valid URI"),
    );
    let client = Client::try_from(config).expect("client builds from a plain HTTP config");

    let err = read_secret_key(&client, "ns", "my-secret", "password")
        .await
        .expect_err("0xFF is not valid UTF-8");
    assert!(
        matches!(&err, SecretError::InvalidUtf8 { name, key }
            if name == "my-secret" && key == "password"),
        "got {err:?}"
    );
}

#[tokio::test]
async fn only_an_api_key_loses_its_line_break() {
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "apiVersion": "v1", "kind": "Secret", "metadata": { "name": "s" },
            "data": { "api-key": "a2V5Cg==", "password": "a2V5Cg==" }
        })))
        .mount(&server)
        .await;
    let config = kube::Config::new(server.uri().parse().expect("mock server URI"));
    let client = Client::try_from(config).expect("client");
    let [key, password] = read_secret_keys(&client, "ns", "s", ["api-key", "password"])
        .await
        .expect("read");
    assert_eq!((key.as_str(), password.as_str()), ("key", "key\n"));
}
