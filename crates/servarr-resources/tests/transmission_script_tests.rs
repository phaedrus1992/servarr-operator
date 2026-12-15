//! Run `apply-settings.sh` against a temporary folder (#918).

use std::fs;
use std::path::Path;
use std::process::Command;

use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use servarr_crds::{AppType, ServarrApp, ServarrAppSpec};

/// The script with its container paths moved into `root`.
fn script_in(root: &Path) -> String {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("tx".into()),
            namespace: Some("media".into()),
            uid: Some("uid".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Transmission,
            ..Default::default()
        },
        status: None,
    };
    let data = servarr_resources::configmap::build(&app)
        .and_then(|map| map.data)
        .expect("config map");
    fs::write(root.join("override.json"), &data["settings-override.json"]).expect("override");
    let root = root.display();
    data["apply-settings.sh"]
        .replace("/config/settings.json", &format!("{root}/settings.json"))
        .replace(
            "/scripts/settings-override.json",
            &format!("{root}/override.json"),
        )
        .replace("/run/secrets/admin", &format!("{root}/admin"))
}

/// Run the script on a `settings.json` with this content.
fn run(settings: &str, with_credentials: bool) -> (bool, String) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    fs::write(root.join("settings.json"), settings).expect("settings");
    if with_credentials {
        fs::create_dir(root.join("admin")).expect("admin dir");
        fs::write(root.join("admin/username"), "user").expect("user");
        fs::write(root.join("admin/password"), "hash").expect("password");
    }
    fs::write(root.join("apply.sh"), script_in(root)).expect("script");
    let out = Command::new("sh")
        .arg(root.join("apply.sh"))
        .output()
        .expect("sh");
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    (out.status.success(), text)
}

#[test]
fn a_good_settings_file_is_applied() {
    let (ok, text) = run("{}", true);
    assert!(ok, "{text}");
    assert!(text.contains("Settings applied"), "{text}");
}

#[test]
fn a_failed_merge_stops_the_pod_when_credentials_are_mounted() {
    let (ok, text) = run("not json", true);
    assert!(!ok, "{text}");
    assert!(text.contains("admin credentials are not in"), "{text}");
}

#[test]
fn an_empty_settings_file_is_created_again() {
    let (ok, text) = run("", true);
    assert!(ok, "{text}");
    assert!(text.contains("Settings applied"), "{text}");
}

#[test]
fn a_failed_merge_without_credentials_only_warns() {
    let (ok, text) = run("not json", false);
    assert!(ok, "{text}");
    assert!(text.contains("Settings NOT applied"), "{text}");
}

/// Run `apply-settings.sh` with a chosen existing settings file and override file, and no
/// credentials. The auth overlay stays empty, so the result is the two-way merge.
fn run_merge(settings: &str, override_json: &str) -> (bool, serde_json::Value) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    // script_in writes override.json from the built config map, so the chosen override
    // goes in after it.
    let script = script_in(root);
    fs::write(root.join("settings.json"), settings).expect("settings");
    fs::write(root.join("override.json"), override_json).expect("override");
    fs::write(root.join("apply.sh"), &script).expect("script");
    let out = Command::new("sh")
        .arg(root.join("apply.sh"))
        .output()
        .expect("sh");
    let merged = fs::read_to_string(root.join("settings.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok());
    (out.status.success(), merged.unwrap_or_default())
}

fn json_object(pairs: &[(String, serde_json::Value)]) -> String {
    let map: serde_json::Map<String, serde_json::Value> = pairs.iter().cloned().collect();
    serde_json::to_string(&serde_json::Value::Object(map)).expect("JSON")
}

proptest::proptest! {
    // Each case starts a shell and jq.
    #![proptest_config(proptest::test_runner::Config::with_cases(16))]

    #[test]
    fn the_override_wins_and_the_existing_keys_survive(
        base_keys in proptest::collection::btree_map("[a-z]{1,8}", 0u32..1000, 0..5),
        over_keys in proptest::collection::btree_map("[a-z]{1,8}", 0u32..1000, 0..5),
    ) {
        let base: Vec<(String, serde_json::Value)> = base_keys
            .into_iter()
            .map(|(k, v)| (k, serde_json::json!(v)))
            .collect();
        let over: Vec<(String, serde_json::Value)> = over_keys
            .into_iter()
            .map(|(k, v)| (k, serde_json::json!(v)))
            .collect();
        let (ok, merged) = run_merge(&json_object(&base), &json_object(&over));
        proptest::prop_assert!(ok);
        // A key in both files takes the override value.
        for (key, value) in &over {
            proptest::prop_assert_eq!(&merged[key], value);
        }
        // A key only in the existing file keeps its value.
        for (key, value) in &base {
            if !over.iter().any(|(k, _)| k == key) {
                proptest::prop_assert_eq!(&merged[key], value);
            }
        }
    }
}

/// Run the start script on a `settings.json`, with a user file and optional credentials.
fn start(user_file: &str, with_credentials: bool) -> (bool, serde_json::Value) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let settings = r#"{"rpc-authentication-required":false,"rpc-whitelist-enabled":false}"#;
    fs::write(root.join("settings.json"), settings).expect("settings");
    fs::write(root.join("user.json"), user_file).expect("user file");
    if with_credentials {
        fs::create_dir(root.join("admin")).expect("admin dir");
        fs::write(root.join("admin/username"), "user").expect("user");
        fs::write(root.join("admin/password"), "hash").expect("password");
    }
    let at = root.display().to_string();
    let script = include_str!("../src/configmap/transmission-start.sh")
        .replace("/config/settings.json", &format!("{at}/settings.json"))
        .replace(
            "/run/servarr/settings-user.json",
            &format!("{at}/user.json"),
        )
        .replace("/run/secrets/admin", &format!("{at}/admin"));
    fs::write(root.join("start.sh"), script).expect("script");
    let status = Command::new("sh")
        .arg(root.join("start.sh"))
        .status()
        .expect("sh");
    let text = fs::read_to_string(root.join("settings.json")).expect("settings");
    (status.success(), serde_json::from_str(&text).expect("JSON"))
}

#[test]
fn the_user_keys_win_over_the_image_and_the_credentials_win_over_both() {
    let user = r#"{"rpc-whitelist-enabled":true,"rpc-authentication-required":false}"#;
    let (ok, settings) = start(user, true);
    assert!(ok);
    assert_eq!(settings["rpc-whitelist-enabled"], true);
    assert_eq!(settings["rpc-authentication-required"], true);
    assert_eq!(settings["rpc-username"], "user");
}

#[test]
fn a_bad_user_file_does_not_stop_the_credentials() {
    let (ok, settings) = start("not json", true);
    assert!(!ok);
    assert_eq!(settings["rpc-authentication-required"], true);
}

proptest::proptest! {
    // Each case starts a shell and jq.
    #![proptest_config(proptest::test_runner::Config::with_cases(16))]

    #[test]
    fn the_start_script_keeps_user_keys_and_credentials(
        keys in proptest::collection::btree_map("[a-z]{1,8}(-[a-z]{1,8})?", 0u32..1000, 0..6)
    ) {
        let user = serde_json::to_string(&keys).expect("JSON");
        let (ok, settings) = start(&user, true);
        proptest::prop_assert!(ok);
        proptest::prop_assert_eq!(&settings["rpc-password"], "hash");
        proptest::prop_assert_eq!(&settings["rpc-authentication-required"], true);
        for (key, value) in keys {
            proptest::prop_assert_eq!(&settings[&key], value);
        }
    }
}
