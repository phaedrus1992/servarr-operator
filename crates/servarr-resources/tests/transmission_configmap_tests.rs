//! ConfigMap tests for the Transmission settings script (#848).
//!
//! Split out of `builder_tests.rs` to keep that module inside the size budget.

use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use servarr_crds::{AppConfig, AppType, ServarrApp, ServarrAppSpec, TransmissionConfig};

fn make_transmission_app() -> ServarrApp {
    ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("test-uid-123".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Transmission,
            ..Default::default()
        },
        status: None,
    }
}

fn script_of(app: &ServarrApp) -> String {
    script_key_of(app, "apply-settings.sh")
}

fn script_key_of(app: &ServarrApp, key: &str) -> String {
    let cm = servarr_resources::configmap::build(app).expect("transmission configmap");
    cm.data.expect("configmap data")[key].clone()
}

#[test]
fn test_configmap_builder_transmission() {
    let app = make_transmission_app();
    let cm = servarr_resources::configmap::build(&app);
    assert!(cm.is_some());

    let cm = cm.unwrap();
    let data = cm.data.unwrap();
    assert!(data.contains_key("settings-override.json"));
    assert!(data.contains_key("apply-settings.sh"));

    let script = &data["apply-settings.sh"];
    assert!(script.contains("jq"));
    assert!(script.contains("chown"));
}

#[test]
fn test_configmap_transmission_settings_script_keeps_secrets_out_of_argv() {
    // #848: the mounted credential files must be read with `jq --rawfile`, so the
    // hash never appears in a process argument list that another pod user can read.
    let script = script_of(&make_transmission_app());

    assert!(script.contains("--rawfile user /run/secrets/admin/username"));
    assert!(script.contains("--rawfile pass /run/secrets/admin/password"));
    assert!(!script.contains("--arg user"));
    assert!(!script.contains("--arg pass"));
    assert!(!script.contains("CRED_PASS=$(cat"));
}

#[test]
fn test_configmap_transmission_settings_script_uses_private_temp_files() {
    // #848: temp files hold credential-derived JSON, so they must be owner-only and
    // removed on every exit path (including a failed jq or copy).
    let script = script_of(&make_transmission_app());

    assert!(script.contains("umask 077"));
    assert!(script.contains("trap cleanup EXIT"));
    assert!(script.contains(r#"rtrimstr("\n")"#));
    // jq quotes the operands in its error text, and one of them holds the hash.
    assert!(!script.contains("$jq_err"));
    assert!(script.contains("settings-override.json is not valid JSON"));
}

#[test]
fn test_configmap_transmission_settings_script_fails_closed_on_a_partial_mount() {
    // A half-mounted credential pair cannot be a legitimate state, so the script stops
    // instead of serving RPC without authentication.
    let script = script_of(&make_transmission_app());

    assert!(script.contains("is mounted but /run/secrets/admin/password is not"));
    assert!(script.contains("is mounted but /run/secrets/admin/username is not"));
    assert!(script.contains("Mount both files, or neither."));
}

#[test]
fn test_configmap_transmission_auth_script_keeps_secrets_out_of_argv() {
    // #848: the second init script injects the same salted hash, so it gets the same
    // treatment as apply-settings.sh.
    let script = script_key_of(&make_transmission_app(), "99-transmission-auth.sh");

    assert!(script.contains("--rawfile user /run/secrets/admin/username"));
    assert!(script.contains("--rawfile pass /run/secrets/admin/password"));
    assert!(!script.contains("--arg user"));
    assert!(!script.contains("--arg pass"));
    assert!(!script.contains("CRED_PASS=$(cat"));
    assert!(script.contains("umask 077"));
    assert!(script.contains("trap cleanup EXIT"));
    assert!(script.contains(">\"$TMP\" 2>/dev/null"));
    assert!(script.contains("is mounted but password is not"));
    assert!(script.contains("is mounted but username is not"));
}

#[test]
fn test_configmap_transmission_chown_uses_shared_default_uid_gid() {
    // #223: the uid/gid fallback in configmap.rs must come from servarr_crds's
    // shared constant, not an independently hardcoded literal, so the two
    // crates cannot silently drift apart.
    let script = script_of(&make_transmission_app());
    let expected = format!(
        "chown {}:{}",
        servarr_crds::DEFAULT_UID,
        servarr_crds::DEFAULT_GID
    );
    assert!(
        script.contains(&expected),
        "expected script to contain '{expected}', got: {script}"
    );
}

#[test]
fn test_configmap_transmission_custom_settings() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("transmission".into()),
            namespace: Some("media".into()),
            uid: Some("uid-tx-custom".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Transmission,
            app_config: Some(AppConfig::Transmission(TransmissionConfig {
                settings: serde_json::json!({
                    "download-dir": "/custom/downloads",
                    "speed-limit-up-enabled": true,
                    "speed-limit-up": 500
                }),
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    };

    let cm = servarr_resources::configmap::build(&app);
    assert!(cm.is_some());
    let cm = cm.unwrap();
    let data = cm.data.unwrap();
    let settings = &data["settings-override.json"];
    assert!(settings.contains("/custom/downloads"));
    assert!(settings.contains("speed-limit-up"));
}

fn with_settings(settings: serde_json::Value) -> ServarrApp {
    let mut app = make_transmission_app();
    app.spec.app_config = Some(AppConfig::Transmission(TransmissionConfig {
        settings,
        ..Default::default()
    }));
    app
}

fn override_of(app: &ServarrApp) -> serde_json::Value {
    serde_json::from_str(&script_key_of(app, "settings-override.json")).expect("JSON")
}

#[test]
fn test_configmap_transmission_user_settings_go_on_top_of_the_defaults() {
    // #888: a block with no `settings` must not drop the operator defaults.
    let empty = override_of(&with_settings(serde_json::json!({})));
    assert_eq!(empty["rpc-whitelist-enabled"], false);
    assert_eq!(empty["download-dir"], "/downloads/complete");

    let user = override_of(&with_settings(serde_json::json!({ "download-dir": "/x" })));
    assert_eq!(user["download-dir"], "/x");
    assert_eq!(user["rpc-whitelist-enabled"], false);
}

#[test]
fn test_configmap_transmission_start_script_gets_only_the_user_settings() {
    // #917: the script applies these again after the image writes its own values.
    let app = with_settings(serde_json::json!({ "rpc-whitelist-enabled": true }));
    let user: serde_json::Value =
        serde_json::from_str(&script_key_of(&app, "settings-user.json")).expect("JSON");
    assert_eq!(user, serde_json::json!({ "rpc-whitelist-enabled": true }));
    assert_eq!(
        script_key_of(&make_transmission_app(), "settings-user.json"),
        "{}"
    );
}

fn mount_paths(app: &ServarrApp) -> Vec<String> {
    let deployment =
        servarr_resources::deployment::build(app, &Default::default()).expect("deployment");
    let pod = deployment.spec.expect("spec").template.spec.expect("pod");
    let main = pod.containers.first().expect("main container").clone();
    main.volume_mounts
        .unwrap_or_default()
        .into_iter()
        .map(|mount| mount.mount_path)
        .collect()
}

#[test]
fn test_deployment_transmission_mounts_the_start_script_for_user_settings() {
    let script = "/custom-cont-init.d/99-transmission-auth.sh".to_string();
    let app = with_settings(serde_json::json!({ "peer-port": 1 }));
    let paths = mount_paths(&app);
    assert!(paths.contains(&script), "{paths:?}");
    assert!(paths.contains(&"/run/servarr/settings-user.json".to_string()));
    assert!(!mount_paths(&make_transmission_app()).contains(&script));
}

#[test]
fn test_configmap_transmission_keeps_loopback_in_a_user_whitelist() {
    let app = with_settings(serde_json::json!({ "rpc-whitelist": "10.*" }));
    assert_eq!(override_of(&app)["rpc-whitelist"], "127.0.0.1,::1,10.*");
    let user: serde_json::Value =
        serde_json::from_str(&script_key_of(&app, "settings-user.json")).expect("JSON");
    assert_eq!(user["rpc-whitelist"], "127.0.0.1,::1,10.*");
}

#[test]
fn test_configmap_transmission_peer_port_reaches_the_daemon() {
    let mut app = make_transmission_app();
    app.spec.app_config = Some(AppConfig::Transmission(TransmissionConfig {
        peer_port: Some(servarr_crds::PeerPortConfig {
            port: 40000,
            ..Default::default()
        }),
        ..Default::default()
    }));
    let settings = override_of(&app);
    assert_eq!(settings["peer-port"], 40000);
    assert_eq!(settings["peer-port-random-on-start"], false);
}
