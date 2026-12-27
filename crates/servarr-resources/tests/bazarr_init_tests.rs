//! The Bazarr init script puts the key of the operator where Bazarr reads it (#1152).

use std::process::Command;

fn run(existing: Option<&str>) -> String {
    let dir = tempfile::tempdir().expect("temporary directory");
    let config = dir.path().join("config.yaml");
    if let Some(text) = existing {
        std::fs::write(&config, text).expect("write the existing config");
    }
    let script = include_str!("../src/configmap/bazarr-init.sh").replace(
        "CONFIG=/config/config/config.yaml",
        &format!("CONFIG='{}'", config.display()),
    );
    let status = Command::new("sh")
        .args(["-c", &script])
        .env("BAZARR_API_KEY", "operator-key")
        .status()
        .expect("run the script");
    assert!(status.success(), "{status}");
    std::fs::read_to_string(config).expect("read the config")
}

#[test]
fn a_new_config_holds_the_key_under_auth() {
    let config = run(None);
    assert!(
        config.starts_with("auth:\n  apikey: operator-key\n"),
        "{config}"
    );
}

#[test]
fn an_existing_config_gets_the_key_under_auth_and_keeps_the_rest() {
    let config = run(Some(
        "auth:\n  apikey: random\n  type: null\ngeneral:\n  apikey: old\nsonarr:\n  apikey: s\n",
    ));
    assert_eq!(
        config,
        "auth:\n  apikey: operator-key\n  type: null\ngeneral:\n  apikey: old\nsonarr:\n  apikey: s\n"
    );
}

#[test]
fn a_config_with_no_auth_section_gets_one() {
    let config = run(Some("general:\n  port: 6767\n"));
    assert_eq!(
        config,
        "general:\n  port: 6767\nauth:\n  apikey: operator-key\n"
    );
}

#[test]
fn a_new_init_script_rolls_the_bazarr_pod() {
    let mut app = servarr_crds::ServarrApp::new(
        "bazarr",
        servarr_crds::ServarrAppSpec {
            app: servarr_crds::AppType::Bazarr,
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some("uid-bazarr".into());
    assert!(servarr_resources::deployment::config_checksum(&app).is_some());
}
