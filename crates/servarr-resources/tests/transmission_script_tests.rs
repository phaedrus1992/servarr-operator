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
