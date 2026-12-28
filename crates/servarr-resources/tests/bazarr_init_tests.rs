//! The Bazarr init script puts the key of the operator where Bazarr reads it (#1152).

use std::process::Command;

fn run(existing: Option<&str>) -> String {
    run_twice(existing).0
}

/// The config after the first and after the second run.
fn run_twice(existing: Option<&str>) -> (String, String) {
    let dir = tempfile::tempdir().expect("temporary directory");
    let config = dir.path().join("config.yaml");
    if let Some(text) = existing {
        std::fs::write(&config, text).expect("write the existing config");
    }
    let script = include_str!("../src/configmap/bazarr-init.sh").replace(
        "CONFIG=/config/config/config.yaml",
        &format!("CONFIG='{}'", config.display()),
    );
    let start = || {
        let status = Command::new("sh")
            .args(["-c", &script])
            .env("BAZARR_API_KEY", "operator-key")
            .status()
            .expect("run the script");
        assert!(status.success(), "{status}");
        std::fs::read_to_string(&config).expect("read the config")
    };
    (start(), start())
}

#[test]
fn a_new_config_holds_the_key_under_auth() {
    let config = run(None);
    assert!(
        config.starts_with("auth:\n  apikey: 'operator-key'\n"),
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
        "auth:\n  apikey: 'operator-key'\n  type: null\ngeneral:\n  apikey: old\nsonarr:\n  apikey: s\n"
    );
}

#[test]
fn a_config_with_no_auth_section_gets_one() {
    let config = run(Some("general:\n  port: 6767\n"));
    assert_eq!(
        config,
        "general:\n  port: 6767\nauth:\n  apikey: 'operator-key'\n"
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

#[test]
fn a_second_run_changes_nothing() {
    for existing in [
        None,
        Some(""),
        Some("auth: {}\ngeneral:\n  port: 1\n"),
        Some("auth:\n# note\n    apikey: random\n"),
        Some("general:\n  port: 1\n"),
    ] {
        let (first, second) = run_twice(existing);
        assert_eq!(first, second, "{existing:?}");
        assert_eq!(
            first.matches("apikey: 'operator-key'").count(),
            1,
            "{first}"
        );
        assert!(!first.contains("random"), "{first}");
    }
}

#[test]
fn an_empty_key_fails_the_start() {
    let script = include_str!("../src/configmap/bazarr-init.sh");
    let status = Command::new("sh")
        .args(["-c", script])
        .env("BAZARR_API_KEY", "")
        .status()
        .expect("run the script");
    assert!(!status.success());
}

/// The key that Bazarr reads from the file that the script wrote for `key`.
fn read_back(key: &str, existing: Option<&str>) -> String {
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
        .env("BAZARR_API_KEY", key)
        .status()
        .expect("run the script");
    assert!(status.success(), "{key:?}: {status}");
    let text = std::fs::read_to_string(&config).expect("read the config");
    let yaml: serde_yaml::Value = serde_yaml::from_str(&text).expect("valid YAML");
    let read = yaml["auth"]["apikey"].as_str();
    read.unwrap_or_else(|| panic!("apikey is not a string: {text}"))
        .to_string()
}

#[test]
fn a_hand_made_key_reads_back_as_the_same_string() {
    for key in [
        "q1+Zr/9a8==",
        "0123",
        "true",
        "null",
        "1_000",
        "a:b",
        "#a",
        "@int5",
        "[a]",
        "it's",
        "a\\b",
    ] {
        for existing in [
            None,
            Some("auth:\n  apikey: random\n"),
            Some("general:\n  port: 1\n"),
        ] {
            assert_eq!(read_back(key, existing), key, "{existing:?}");
        }
    }
}

#[test]
fn a_line_break_at_the_end_of_the_key_is_dropped() {
    for key in ["abc\n", "abc\r\n", "abc\n\n"] {
        assert_eq!(read_back(key, None), "abc", "{key:?}");
    }
}

#[test]
fn a_key_that_an_http_header_cannot_hold_fails_and_names_the_secret() {
    let script = include_str!("../src/configmap/bazarr-init.sh");
    let keys = [
        "a\nb",
        "a\rb",
        "\n",
        "a b",
        "a: b",
        "a #b",
        " a",
        "a ",
        "a\tb",
        "a\u{1}b",
        "caf\u{e9}",
    ];
    for key in keys {
        let output = Command::new("sh")
            .args(["-c", script])
            .env("BAZARR_API_KEY", key)
            .env("BAZARR_API_KEY_SECRET", "media-bazarr-api-key")
            .output()
            .expect("run the script");
        assert!(!output.status.success(), "{key:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("media-bazarr-api-key"),
            "{key:?}"
        );
    }
}

proptest::proptest! {
    // Each case starts a shell twice for each shape, so the count stays low.
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(48))]

    #[test]
    fn each_visible_ascii_key_reads_back(key in "[!-~]{1,48}") {
        for existing in [None, Some("auth:\n  apikey: random\n")] {
            proptest::prop_assert_eq!(read_back(&key, existing), key.clone());
        }
    }
}

#[test]
fn the_init_container_names_the_secret_that_it_reads() {
    let mut app = servarr_crds::ServarrApp::new(
        "bazarr",
        servarr_crds::ServarrAppSpec {
            app: servarr_crds::AppType::Bazarr,
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some("uid-bazarr".into());
    let deployment = servarr_resources::deployment::build(&app, &Default::default())
        .expect("build the deployment");
    let pod = deployment
        .spec
        .and_then(|s| s.template.spec)
        .expect("pod spec");
    let init = pod
        .init_containers
        .unwrap_or_default()
        .into_iter()
        .find(|c| c.name == "bazarr-init")
        .expect("bazarr-init");
    let env = init.env.unwrap_or_default();
    let named = env
        .iter()
        .find(|e| e.name == "BAZARR_API_KEY_SECRET")
        .and_then(|e| e.value.clone());
    let read = env
        .iter()
        .find(|e| e.name == "BAZARR_API_KEY")
        .and_then(|e| e.value_from.as_ref()?.secret_key_ref.as_ref())
        .map(|r| r.name.clone());
    assert_eq!(named, read);
    assert!(named.is_some());
}
