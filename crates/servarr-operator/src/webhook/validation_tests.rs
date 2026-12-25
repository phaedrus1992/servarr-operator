use proptest::prelude::*;
use serde_json::json;
use servarr_crds::*;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::testhelpers::{arb_malformed_spec_json, minimal_spec, wrap_spec_as_object};
use super::*;
use crate::testutils::build_mock_client;

// ── validate_identity_immutable ──

#[test]
fn identity_immutable_no_old_object() {
    let spec = minimal_spec(AppType::Sonarr);
    let mut errors = Vec::new();
    validate_identity_immutable(&spec, None, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn identity_immutable_same_type_and_instance() {
    let old_spec = minimal_spec(AppType::Sonarr);
    let new_spec = minimal_spec(AppType::Sonarr);
    let old_obj = wrap_spec_as_object(&old_spec);
    let mut errors = Vec::new();
    validate_identity_immutable(&new_spec, Some(&old_obj), &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn identity_immutable_different_app_type() {
    let old_spec = minimal_spec(AppType::Sonarr);
    let mut new_spec = minimal_spec(AppType::Radarr);
    new_spec.instance = None;
    let old_obj = wrap_spec_as_object(&old_spec);
    let mut errors = Vec::new();
    validate_identity_immutable(&new_spec, Some(&old_obj), &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("immutable"));
    assert!(errors[0].contains("app"));
}

#[test]
fn identity_immutable_different_instance() {
    let mut old_spec = minimal_spec(AppType::Sonarr);
    old_spec.instance = Some("default".into());
    let mut new_spec = minimal_spec(AppType::Sonarr);
    new_spec.instance = Some("4k".into());
    let old_obj = wrap_spec_as_object(&old_spec);
    let mut errors = Vec::new();
    validate_identity_immutable(&new_spec, Some(&old_obj), &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("immutable"));
    assert!(errors[0].contains("instance"));
}

#[test]
fn identity_immutable_malformed_old_spec_rejects() {
    // #720: `old_object.spec` present but failing to deserialize as `ServarrAppSpec` (e.g. a
    // stored object from an incompatible version) must not silently skip the immutability
    // check -- that's a fail-open on the one layer whose job is to reject it.
    let new_spec = minimal_spec(AppType::Sonarr);
    let old_obj = serde_json::json!({ "spec": {} }); // missing required `app` field
    let mut errors = Vec::new();
    validate_identity_immutable(&new_spec, Some(&old_obj), &mut errors);
    assert_eq!(errors.len(), 1, "got {errors:?}");
    assert!(errors[0].contains("identity"), "got {errors:?}");
}

#[test]
fn identity_immutable_old_object_without_spec_key_rejects() {
    // Security-audit follow-up on #720: the fail-closed branch only fired when
    // `old_object.spec` was *present but unparseable*. An `old_object` present without a
    // `spec` key at all fell through to `old_spec_value.is_some() == false`, silently
    // skipping the check exactly like #720 was meant to close. `validate_identity_immutable`
    // is only called on UPDATE (the dispatch in validation.rs), where `old_object` is always
    // present, so a present-but-spec-less old object is as ambiguous as an unparseable one.
    let new_spec = minimal_spec(AppType::Sonarr);
    let old_obj = serde_json::json!({}); // old_object present, no "spec" key at all
    let mut errors = Vec::new();
    validate_identity_immutable(&new_spec, Some(&old_obj), &mut errors);
    assert_eq!(errors.len(), 1, "got {errors:?}");
    assert!(errors[0].contains("identity"), "got {errors:?}");
}

proptest! {
    #[test]
    fn identity_immutable_rejects_whenever_old_spec_fails_to_parse(
        bad_spec in arb_malformed_spec_json()
    ) {
        // Property-test-gap-finder follow-up on #720: for any JSON shape that fails to
        // deserialize as `ServarrAppSpec`, the immutability check must reject rather than
        // silently pass through -- covering arbitrary malformed shapes, not just the two
        // hand-picked cases above.
        let new_spec = minimal_spec(AppType::Sonarr);
        let old_obj = serde_json::json!({ "spec": bad_spec.clone() });
        let mut errors = Vec::new();
        validate_identity_immutable(&new_spec, Some(&old_obj), &mut errors);

        let parses = serde_json::from_value::<ServarrAppSpec>(bad_spec).is_ok();
        if !parses {
            prop_assert!(!errors.is_empty(), "old spec failed to parse but no error was raised");
        }
    }
}

// ── validate_no_duplicate_instance (admission-rejection message sanitization) ──

#[tokio::test]
async fn validate_spec_duplicate_check_error_sanitizes_message() {
    let mock_server = MockServer::start().await;
    let client = build_mock_client(&mock_server.uri()).await;

    // The list call fails with a 403 whose message echoes a service-account name — must not
    // leak into the admission-webhook rejection message shown to whoever ran `kubectl apply`.
    Mock::given(method("GET"))
        .and(path(
            "/apis/servarr.dev/v1alpha1/namespaces/test/servarrapps",
        ))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "apiVersion": "v1",
            "kind": "Status",
            "metadata": {},
            "status": "Failure",
            "message": "forbidden: User \"system:serviceaccount:test:leaked-sa\" cannot list",
            "reason": "Forbidden",
            "code": 403
        })))
        .mount(&mock_server)
        .await;

    let object = json!({ "spec": { "app": "Sonarr" } });

    let result = validate_spec(&object, None, "CREATE", "test", &client).await;

    let err = result.expect_err("expected the duplicate-check API failure to surface as an error");
    assert!(err.contains("403"), "should keep the status code: {err}");
    assert!(
        !err.contains("leaked-sa"),
        "must not leak the raw API server message: {err}"
    );
}

#[tokio::test]
async fn validate_spec_allows_an_object_that_is_being_deleted() {
    let client = crate::testutils::build_mock_client("http://127.0.0.1:1").await;
    let object = serde_json::json!({
        "metadata": { "deletionTimestamp": "2026-01-01T00:00:00Z" },
        "spec": { "app": "Sonarr", "resources": {
            "limits": { "cpu": "-1", "memory": "1Gi" },
            "requests": { "cpu": "1", "memory": "1Gi" },
        }},
    });
    let result = validate_spec(&object, Some(&object), "UPDATE", "media", &client).await;
    assert_eq!(result, Ok(()));
}

#[tokio::test]
async fn validate_spec_skips_only_an_unchanged_spec() {
    let client = crate::testutils::build_mock_client("http://127.0.0.1:1").await;
    let object = |cpu: &str, deleted: serde_json::Value| {
        serde_json::json!({
            "metadata": { "deletionTimestamp": deleted },
            "spec": { "app": "Sonarr", "resources": {
                "limits": { "cpu": cpu, "memory": "1Gi" },
                "requests": { "cpu": "1", "memory": "1Gi" },
            }},
        })
    };
    let stamp = serde_json::json!("2026-01-01T00:00:00Z");
    let changed = validate_spec(
        &object("-1", stamp.clone()),
        Some(&object("2", stamp)),
        "UPDATE",
        "media",
        &client,
    )
    .await;
    let message = changed.expect_err("a changed spec is checked");
    assert!(message.contains("cpu"), "{message}");

    let null = object("-1", serde_json::Value::Null);
    let result = validate_spec(&null, Some(&null), "UPDATE", "media", &client).await;
    assert_eq!(
        result,
        Ok(()),
        "a metadata write of an unchanged spec passes"
    );
}

#[tokio::test]
async fn validate_spec_checks_a_deleting_object_with_no_old_object() {
    let client = crate::testutils::build_mock_client("http://127.0.0.1:1").await;
    let object = serde_json::json!({
        "metadata": { "deletionTimestamp": "2026-01-01T00:00:00Z" },
        "spec": { "app": "Sonarr", "resources": {
            "limits": { "cpu": "-1", "memory": "1Gi" },
            "requests": { "cpu": "1", "memory": "1Gi" },
        }},
    });

    let result = validate_spec(&object, None, "UPDATE", "media", &client).await;

    let message = result.expect_err("without an old object the delete skip does not apply");
    assert!(message.contains("cpu"), "{message}");
}

#[test]
fn a_media_stack_names_each_bad_quantity() {
    let object = serde_json::json!({
        "kind": "MediaStack",
        "spec": {
            "nfs": { "storageSize": "lots" },
            "apps": [{
                "app": "Sonarr",
                "resources": { "limits": { "cpu": "fast" } }
            }]
        }
    });

    let message = validate_media_stack(&object, None).expect_err("two bad quantities");

    assert!(message.contains("nfs.storageSize (lots)"), "{message}");
    assert!(message.contains("resources.limits.cpu (fast)"), "{message}");
}

#[test]
fn a_media_stack_with_good_quantities_passes() {
    let object = serde_json::json!({
        "kind": "MediaStack",
        "spec": { "apps": [{ "app": "Sonarr" }] }
    });

    assert_eq!(validate_media_stack(&object, None), Ok(()));
}

#[test]
fn a_media_stack_skips_a_disabled_app() {
    let object = serde_json::json!({
        "kind": "MediaStack",
        "spec": { "apps": [{ "app": "Lidarr", "enabled": false, "split4k": true }] }
    });

    assert_eq!(validate_media_stack(&object, None), Ok(()));
}

#[test]
fn a_media_stack_names_the_child_that_it_makes() {
    let object = serde_json::json!({
        "kind": "MediaStack",
        "metadata": { "name": "home", "namespace": "media" },
        "spec": { "apps": [{ "app": "Sonarr", "resources": { "limits": { "cpu": "fast" } } }] }
    });

    let message = validate_media_stack(&object, None).expect_err("a bad quantity");

    assert!(message.contains("home-sonarr: "), "{message}");
}

#[test]
fn a_media_stack_app_with_a_reserved_mount_path_is_refused() {
    let object = serde_json::json!({
        "kind": "MediaStack",
        "spec": { "apps": [{ "app": "Transmission", "persistence": {
            "volumes": [{ "name": "override", "mountPath": "/watch", "size": "1Gi" }]
        } }] }
    });

    let message = validate_media_stack(&object, None).expect_err("a reserved path");

    assert!(message.contains("reserved by the operator"), "{message}");
}

#[tokio::test]
async fn validate_spec_checks_nfs_paths_and_volume_sizes() {
    let client = crate::testutils::build_mock_client("http://127.0.0.1:1").await;
    let object = serde_json::json!({ "spec": { "app": "Sonarr", "persistence": {
        "volumes": [{ "name": "scratch", "mountPath": "/scratch", "size": "0" }],
        "nfsMounts": [{ "name": "tv", "server": "nas", "path": "tv", "mountPath": "/tv" }]
    } } });

    let result = validate_spec(&object, None, "UPDATE", "media", &client).await;

    let message = result.expect_err("a bad size and a bad path");
    assert!(message.contains("'scratch': size (0)"), "{message}");
    assert!(message.contains("must be absolute"), "{message}");
}

#[test]
fn a_media_stack_checks_child_paths_and_only_a_used_storage_size() {
    let object = serde_json::json!({
        "kind": "MediaStack",
        "spec": {
            "nfs": { "externalServer": "nas", "storageSize": "0" },
            "apps": [{ "app": "Sonarr", "persistence": {
                "volumes": [{ "name": "scratch", "mountPath": "/scratch", "size": "0" }]
            } }]
        }
    });

    let message = validate_media_stack(&object, None).expect_err("a bad child size");

    assert!(message.contains("'scratch': size (0)"), "{message}");
    assert!(!message.contains("nfs.storageSize"), "{message}");
}

#[test]
fn a_media_stack_names_a_relative_media_path_once() {
    let object = serde_json::json!({
        "kind": "MediaStack",
        "spec": {
            "nfs": { "externalServer": "nas", "externalPath": "/volume1", "moviesPath": "movies" },
            "apps": [{ "app": "Radarr" }, { "app": "Transmission" }]
        }
    });

    let message = validate_media_stack(&object, None).expect_err("a relative path");

    assert_eq!(
        message,
        "spec.nfs.moviesPath 'movies': the path must be absolute"
    );
}

#[test]
fn a_media_stack_with_no_nfs_server_ignores_its_media_paths() {
    let object = serde_json::json!({
        "kind": "MediaStack",
        "spec": { "nfs": { "enabled": false, "moviesPath": "movies" }, "apps": [] }
    });

    assert_eq!(validate_media_stack(&object, None), Ok(()));
}

#[test]
fn a_media_stack_names_each_bad_nfs_field() {
    let object = serde_json::json!({
        "kind": "MediaStack",
        "spec": {
            "nfs": { "externalServer": "nas", "externalPath": "volume1", "tvPath": "" },
            "apps": []
        }
    });

    let message = validate_media_stack(&object, None).expect_err("two bad paths");

    assert_eq!(
        message,
        "spec.nfs.tvPath '': the path must be absolute; \
         spec.nfs.externalPath 'volume1': the path must be absolute"
    );
}

#[test]
fn a_bad_claim_size_does_not_hide_a_bad_child_mount_path() {
    let object = serde_json::json!({
        "kind": "MediaStack",
        "spec": {
            "nfs": { "storageSize": "0" },
            "apps": [{ "app": "Radarr", "persistence": { "nfsMounts": [
                { "name": "extra", "server": "nas", "path": "relative", "mountPath": "/extra" }
            ] } }]
        }
    });

    let message = validate_media_stack(&object, None).expect_err("two errors");

    assert!(message.contains("spec.nfs.storageSize"), "{message}");
    assert!(message.contains("relative"), "{message}");
}

#[test]
fn a_new_mount_path_with_an_empty_segment_is_refused() {
    for path in ["//", "/a//", "/a//b"] {
        let object = serde_json::json!({
            "kind": "MediaStack",
            "spec": { "apps": [{ "app": "Radarr", "persistence": { "volumes": [
                { "name": "extra", "mountPath": path }
            ] } }] }
        });

        let message = validate_media_stack(&object, None).expect_err(path);

        assert!(message.contains("empty segment"), "{message}");
    }
}

#[test]
fn a_stored_stack_keeps_a_mount_path_with_an_empty_segment() {
    let stack = |port: i32| {
        serde_json::json!({
            "kind": "MediaStack",
            "metadata": { "name": "media", "namespace": "test" },
            "spec": { "apps": [{ "app": "Radarr", "service": { "ports": [
                { "name": "http", "port": port }
            ] }, "persistence": { "volumes": [{ "name": "extra", "mountPath": "/a//b" }] } }] }
        })
    };

    assert_eq!(validate_media_stack(&stack(2), Some(&stack(1))), Ok(()));
}
