use super::*;
use proptest::prelude::*;

/// Regression guard for #540: `LEGACY_APP_TYPE_ALIASES` is a hand-maintained mirror of
/// the `#[serde(alias = "...")]` attributes on `AppType`'s variants (schemars can't see
/// serde aliases, so this list exists to fold them into the generated schema). A typo'd
/// or stale entry would make the CRD schema *accept* a value the operator's Deserialize
/// then rejects -- the exact failure mode #540 was about, inverted.
#[test]
fn every_legacy_app_type_alias_deserializes() {
    for alias in LEGACY_APP_TYPE_ALIASES {
        let parsed: Result<AppType, _> = serde_json::from_value(serde_json::json!(alias));
        assert!(
            parsed.is_ok(),
            "LEGACY_APP_TYPE_ALIASES entry {alias:?} does not deserialize to a valid \
             AppType -- the schema would accept a value the operator rejects"
        );
    }
}

/// Guards against the schema silently growing extra or duplicate entries: it must
/// contain exactly one value per current variant plus one per legacy alias, no more.
#[test]
fn schema_enum_length_matches_all_variants_plus_legacy_aliases() {
    let schema = schemars::schema_for!(AppType);
    let enum_len = schema
        .get("enum")
        .and_then(|v| v.as_array())
        .expect("AppType schema should have an enum array")
        .len();
    assert_eq!(
        enum_len,
        AppType::ALL.len() + LEGACY_APP_TYPE_ALIASES.len(),
        "schema enum length drifted from AppType::ALL + LEGACY_APP_TYPE_ALIASES"
    );
}

/// Every variant survives a serde roundtrip: serialize then deserialize returns the
/// same variant. The example test covers only Sonarr; this covers all of them (#548).
#[test]
fn prop_app_type_serde_roundtrip() {
    proptest!(|(index in 0usize..AppType::ALL.len())| {
        let app = &AppType::ALL[index];
        let json = serde_json::to_string(app).expect("AppType serializes to a string");
        let back: AppType = serde_json::from_str(&json).expect("AppType deserializes");
        prop_assert!(back == *app, "roundtrip changed {app:?} into {back:?}");
    });
}

/// The generated schema enum contains every current variant's serde wire value. A variant
/// missing from the enum would make a manifest using it fail CRD admission even
/// though the operator accepts it (#548).
#[test]
fn prop_app_type_schema_contains_every_variant() {
    let schema = schemars::schema_for!(AppType);
    let enum_values: Vec<String> = schema
        .get("enum")
        .and_then(|v| v.as_array())
        .expect("AppType schema has an enum")
        .iter()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    proptest!(|(index in 0usize..AppType::ALL.len())| {
        let app = &AppType::ALL[index];
        let wire: String = serde_json::from_str(
            &serde_json::to_string(app).expect("AppType serializes to a string")
        ).expect("AppType serializes to a string");
        prop_assert!(
            enum_values.contains(&wire),
            "schema enum is missing the wire value {wire:?} for {:?}", app
        );
    });
}

/// The schema enum has no duplicate values. Kubernetes rejects a structural schema
/// with duplicate enum values, so a duplicate here would break admission for every
/// manifest (#548).
#[test]
fn prop_app_type_schema_has_no_duplicates() {
    let schema = schemars::schema_for!(AppType);
    let enum_values: Vec<String> = schema
        .get("enum")
        .and_then(|v| v.as_array())
        .expect("AppType schema has an enum")
        .iter()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    let mut sorted = enum_values.clone();
    sorted.sort();
    let unique = sorted.iter().fold(1, |count, w| {
        count + usize::from(w != sorted.get(count - 1).unwrap())
    });
    assert_eq!(
        enum_values.len(),
        unique,
        "schema enum has duplicate values: {enum_values:?}"
    );
}

/// Schema generation is idempotent: repeated calls produce the same schema. A
/// non-idempotent generator would make the CRD schema drift between controller
/// restarts (#548).
#[test]
fn prop_app_type_schema_is_idempotent() {
    let first = schemars::schema_for!(AppType);
    let second = schemars::schema_for!(AppType);
    assert_eq!(
        serde_json::to_value(&first).expect("schema serializes"),
        serde_json::to_value(&second).expect("schema serializes"),
        "AppType schema generation is not idempotent"
    );
}

/// `bootstrap_pending` gates the first-run ingress restriction (#973, #786).
/// The network policy keeps ingress closed until the bootstrap finishes, so a
/// wrong answer here opens or closes the wrong door. This test pins each branch:
/// a non-bootstrap app is never pending, a bootstrap app without admin
/// credentials is never pending, and a bootstrap app with credentials is pending
/// until the `BootstrapReady` condition reports `True`.
#[test]
fn bootstrap_pending_tracks_first_run() {
    use super::super::status::{Condition, condition_types};
    use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;

    let creds = Some(AdminCredentialsSpec {
        secret_name: "cleanuparr-admin".to_string(),
    });

    let app = |app_type: AppType,
               admin_credentials: Option<AdminCredentialsSpec>,
               status: Option<ServarrAppStatus>| ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: app_type,
            admin_credentials,
            ..Default::default()
        },
        status,
    };

    // A non-bootstrap app is never bootstrap-pending, even with credentials.
    assert!(
        !app(AppType::Sonarr, creds.clone(), None).bootstrap_pending(),
        "Sonarr must never be bootstrap-pending"
    );

    // Cleanuparr without admin credentials is never bootstrap-pending.
    assert!(
        !app(AppType::Cleanuparr, None, None).bootstrap_pending(),
        "Cleanuparr without admin credentials must not be bootstrap-pending"
    );

    // Cleanuparr with credentials and no status is bootstrap-pending.
    assert!(
        app(AppType::Cleanuparr, creds.clone(), None).bootstrap_pending(),
        "Cleanuparr with credentials and no status must be bootstrap-pending"
    );

    // Houndarr with credentials and no status is bootstrap-pending.
    assert!(
        app(AppType::Houndarr, creds.clone(), None).bootstrap_pending(),
        "Houndarr with credentials and no status must be bootstrap-pending"
    );

    // A BootstrapReady condition that is not True keeps it pending.
    let not_ready = Some(ServarrAppStatus {
        conditions: vec![Condition {
            condition_type: condition_types::BOOTSTRAP_READY.to_string(),
            status: "False".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });
    assert!(
        app(AppType::Cleanuparr, creds.clone(), not_ready).bootstrap_pending(),
        "a BootstrapReady condition that is not True must keep it pending"
    );

    // A BootstrapReady condition of True clears the pending state.
    let ready = Some(ServarrAppStatus {
        conditions: vec![Condition {
            condition_type: condition_types::BOOTSTRAP_READY.to_string(),
            status: "True".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });
    assert!(
        !app(AppType::Cleanuparr, creds.clone(), ready.clone()).bootstrap_pending(),
        "a BootstrapReady condition of True must clear bootstrap-pending"
    );

    // Houndarr with a True condition clears the pending state.
    assert!(
        !app(AppType::Houndarr, creds, ready).bootstrap_pending(),
        "Houndarr with a True condition must clear bootstrap-pending"
    );
}

/// `houndarr_admin_secret` prefers the generic reference and falls back to the
/// legacy one; `houndarr_bootstrap_available` is true only with the generic one (#786).
#[test]
fn houndarr_admin_secret_resolution() {
    let spec = |generic: Option<&str>, legacy: Option<&str>| ServarrAppSpec {
        admin_credentials: generic.map(|name| AdminCredentialsSpec {
            secret_name: name.to_string(),
        }),
        houndarr_sync: Some(HoundarrSyncSpec {
            admin_credentials_secret: legacy.map(str::to_string),
            ..Default::default()
        }),
        ..Default::default()
    };

    // Generic only: sync uses it, bootstrap is available.
    let generic_only = spec(Some("generic-admin"), None);
    assert_eq!(generic_only.houndarr_admin_secret(), Some("generic-admin"));
    assert!(generic_only.houndarr_bootstrap_available());

    // Legacy only: sync authenticates with it, but bootstrap is not available.
    let legacy_only = spec(None, Some("legacy-admin"));
    assert_eq!(legacy_only.houndarr_admin_secret(), Some("legacy-admin"));
    assert!(!legacy_only.houndarr_bootstrap_available());

    // Both set (the webhook rejects a mismatch, so they are equal): generic wins.
    let both = spec(Some("shared-admin"), Some("shared-admin"));
    assert_eq!(both.houndarr_admin_secret(), Some("shared-admin"));
    assert!(both.houndarr_bootstrap_available());

    // Neither set: no secret to log in with.
    let neither = spec(None, None);
    assert_eq!(neither.houndarr_admin_secret(), None);
    assert!(!neither.houndarr_bootstrap_available());
}

/// `AppType::inline_schema` must return `true` so the enum is inlined into the spec schema
/// instead of emitted as a `$ref`. Mutation testing (#640) showed this was unasserted, so a
/// mutant that returned `false` would silently change the generated CRD schema.
#[test]
fn app_type_schema_is_inlined_in_spec() {
    let schema = schemars::schema_for!(ServarrAppSpec);
    let app_prop = schema
        .get("properties")
        .and_then(|p| p.get("app"))
        .expect("app property in schema");
    assert!(
        app_prop.get("enum").is_some(),
        "AppType must be inlined in the spec schema, got {app_prop:?}"
    );
    assert!(
        app_prop.get("$ref").is_none(),
        "AppType must not be a $ref in the spec schema; inline_schema must be true"
    );
}

/// `nullable_app_config_schema` sets `nullable: true` on the AppConfig schema, because the
/// default `Option<AppConfig>` schema uses an `anyOf` form Kubernetes rejects. Mutation
/// testing (#640) showed this was unasserted, so a mutant that returned an empty schema
/// would drop the nullable marker and break CRD admission.
#[test]
fn app_config_schema_is_nullable() {
    let schema = schemars::schema_for!(ServarrAppSpec);
    let app_config_prop = schema
        .get("properties")
        .and_then(|p| p.get("appConfig"))
        .expect("appConfig property in schema");
    assert_eq!(
        app_config_prop.get("nullable").and_then(|v| v.as_bool()),
        Some(true),
        "app_config schema must be nullable"
    );
}
