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
    assert!(script.contains("> \"$TMP\" 2>/dev/null"));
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

/// Run both Transmission init scripts against temp directories and return `settings.json`.
fn run_init_scripts(app: &ServarrApp, with_credentials: bool) -> serde_json::Value {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().to_str().expect("utf-8 tempdir").to_owned();
    for sub in ["config", "scripts", "secrets"] {
        std::fs::create_dir(dir.path().join(sub)).expect("create dir");
    }
    if with_credentials {
        std::fs::write(dir.path().join("secrets/username"), "admin").expect("write username");
        std::fs::write(dir.path().join("secrets/password"), "{hash").expect("write password");
    }
    std::fs::write(
        dir.path().join("scripts/settings-override.json"),
        script_key_of(app, "settings-override.json"),
    )
    .expect("write override");

    for key in ["apply-settings.sh", "99-transmission-auth.sh"] {
        let script = script_key_of(app, key)
            .replace("/config/", &format!("{root}/config/"))
            .replace("/scripts/", &format!("{root}/scripts/"))
            .replace("/run/secrets/admin/", &format!("{root}/secrets/"));
        let status = std::process::Command::new("sh")
            .arg("-c")
            .arg(script)
            .status()
            .expect("run script");
        assert!(status.success(), "{key} failed");
    }

    let settings = std::fs::read_to_string(dir.path().join("config/settings.json"))
        .expect("read settings.json");
    serde_json::from_str(&settings).expect("settings.json is JSON")
}

fn app_with_settings(settings: serde_json::Value) -> ServarrApp {
    let mut app = make_transmission_app();
    app.spec.app_config = Some(AppConfig::Transmission(TransmissionConfig {
        settings,
        ..Default::default()
    }));
    app
}

#[test]
fn whitelist_stays_on_without_credentials() {
    let settings = run_init_scripts(&make_transmission_app(), false);
    assert_eq!(settings["rpc-whitelist-enabled"], true);
}

#[test]
fn whitelist_is_off_with_credentials() {
    let settings = run_init_scripts(&make_transmission_app(), true);
    assert_eq!(settings["rpc-whitelist-enabled"], false);
    assert_eq!(settings["rpc-authentication-required"], true);
}

#[test]
fn settings_map_without_whitelist_key_gets_it_off_with_credentials() {
    let app = app_with_settings(serde_json::json!({ "download-queue-size": 9 }));
    let settings = run_init_scripts(&app, true);
    assert_eq!(settings["rpc-whitelist-enabled"], false);
}

#[test]
fn explicit_whitelist_setting_wins_over_the_auth_overlay() {
    let app = app_with_settings(serde_json::json!({ "rpc-whitelist-enabled": true }));
    let settings = run_init_scripts(&app, true);
    assert_eq!(settings["rpc-whitelist-enabled"], true);
}
