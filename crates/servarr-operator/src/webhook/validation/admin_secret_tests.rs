use servarr_crds::*;

use super::super::testhelpers::minimal_spec;
use super::*;

// ── validate_admin_secret_not_derived ──

fn spec_with_admin_secret(app: AppType, secret_name: &str) -> ServarrAppSpec {
    let mut spec = minimal_spec(app);
    spec.admin_credentials = Some(AdminCredentialsSpec {
        secret_name: secret_name.into(),
    });
    spec
}

/// The operator writes `<app>-rpc-password` for a Transmission app. An admin Secret with that
/// name would be overwritten with a hash of its own hash (#848).
#[test]
fn admin_secret_named_like_the_derived_secret_is_rejected_for_transmission() {
    let spec = spec_with_admin_secret(AppType::Transmission, "tx-rpc-password");
    let mut errors = Vec::new();
    validate_admin_secret_not_derived(&spec, Some("tx"), &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("tx-rpc-password"), "got {errors:?}");
}

#[test]
fn other_admin_secret_names_apps_and_missing_names_are_accepted() {
    let mut errors = Vec::new();
    let ok = spec_with_admin_secret(AppType::Transmission, "tx-admin");
    validate_admin_secret_not_derived(&ok, Some("tx"), &mut errors);
    let other_app = spec_with_admin_secret(AppType::Sonarr, "tx-rpc-password");
    validate_admin_secret_not_derived(&other_app, Some("tx"), &mut errors);
    let reserved = spec_with_admin_secret(AppType::Transmission, "tx-rpc-password");
    validate_admin_secret_not_derived(&reserved, None, &mut errors);
    validate_admin_secret_not_derived(
        &minimal_spec(AppType::Transmission),
        Some("tx"),
        &mut errors,
    );
    assert!(errors.is_empty(), "got {errors:?}");
}
