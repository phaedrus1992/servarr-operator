//! The config of Unpackerr stays valid TOML for any API key and URL (#1165).

use std::path::Path;
use std::process::{Command, Output};

use servarr_crds::{
    AppConfig, AppType, ServarrApp, ServarrAppSpec, UnpackerrArrInstance, UnpackerrConfig,
};

/// Run the init script of an Unpackerr with one Sonarr, with `/config` moved to `dir`.
fn run(dir: &Path, url: &str, api_key: &str) -> Output {
    let mut app = ServarrApp::new(
        "unpackerr",
        ServarrAppSpec {
            app: AppType::Unpackerr,
            app_config: Some(AppConfig::Unpackerr(UnpackerrConfig {
                sonarr: Some(UnpackerrArrInstance {
                    url: url.into(),
                    api_key_secret: "sonarr-api-key".into(),
                }),
                radarr: None,
                lidarr: None,
                readarr: None,
            })),
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some("uid-unpackerr".into());
    let map = servarr_resources::configmap::build_unpackerr_init(&app).expect("a ConfigMap");
    let script = map.data.expect("data")["unpackerr-init.sh"].replace(
        "CONFIG=/config/unpackerr.conf",
        &format!("CONFIG='{}'", dir.join("unpackerr.conf").display()),
    );
    Command::new("sh")
        .args(["-c", &script])
        .env("UNPACKERR_SONARR_0_URL", url)
        .env("UNPACKERR_SONARR_0_APIKEY", api_key)
        .output()
        .expect("run the script")
}

/// The URL and the API key that a TOML reader finds in the file.
fn written(url: &str, api_key: &str) -> (String, String) {
    let dir = tempfile::tempdir().expect("temporary directory");
    let output = run(dir.path(), url, api_key);
    assert!(output.status.success(), "{output:?}");
    let text = std::fs::read_to_string(dir.path().join("unpackerr.conf")).expect("the file");
    let table: toml::Table = toml::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"));
    let entry = |key: &str| {
        table["sonarr"][0][key]
            .as_str()
            .expect("a string")
            .to_string()
    };
    (entry("url"), entry("api_key"))
}

#[test]
fn a_key_with_a_quote_or_a_backslash_stays_as_it_is() {
    for key in [r#"a"b"#, r"a\b", r#"\"$(id)`id`"#, "0123abcd", "é # ' ="] {
        let (url, found) = written("http://sonarr:8989", key);
        assert_eq!(found, key);
        assert_eq!(url, "http://sonarr:8989");
    }
}

#[test]
fn a_line_break_at_the_end_of_a_key_is_dropped() {
    assert_eq!(written("http://sonarr:8989", "abc\r\n").1, "abc");
}

#[test]
fn a_control_character_is_refused_and_no_file_stays() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let output = run(dir.path(), "http://sonarr:8989", "a\nb");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("UNPACKERR_SONARR_0_APIKEY"), "{message}");
    let left = std::fs::read_dir(dir.path()).expect("list").count();
    assert_eq!(left, 0, "no partial file stays");
}

proptest::proptest! {
    // Each case starts a shell, so the count stays low.
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(48))]

    #[test]
    fn any_printable_key_and_url_are_read_back(key in "\\PC{1,24}", url in "\\PC{1,24}") {
        proptest::prop_assert_eq!(written(&url, &key), (url, key));
    }
}

#[test]
fn a_user_other_than_the_writer_can_read_the_file() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("temporary directory");
    assert!(
        run(dir.path(), "http://sonarr:8989", "abc")
            .status
            .success()
    );
    let file = std::fs::metadata(dir.path().join("unpackerr.conf")).expect("the file");
    assert_eq!(file.permissions().mode() & 0o777, 0o644);
}

#[test]
fn an_empty_key_is_refused_so_that_a_later_start_can_write_it() {
    for key in ["", "\n"] {
        let dir = tempfile::tempdir().expect("temporary directory");
        let output = run(dir.path(), "http://sonarr:8989", key);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(!dir.path().join("unpackerr.conf").exists(), "{key:?}");
    }
}
