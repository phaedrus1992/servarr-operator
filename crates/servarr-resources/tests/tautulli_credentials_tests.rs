//! The Tautulli init script writes the admin login into config.ini (#1173).

use std::process::Command;

use servarr_crds::{AdminCredentialsSpec, AppType, ServarrApp, ServarrAppSpec};

/// A stand-in for the hash module of Tautulli, with the same two functions.
const HASHES: &str = "def make_hash(p):\n    return 'H$' + p\n\
                      def check_hash(p, h):\n    return h == 'H$' + p\n";

/// The file after two runs of the script, which must be equal.
fn run(existing: Option<&str>, username: &str, password: &str) -> String {
    let dir = tempfile::tempdir().expect("temporary directory");
    std::fs::write(dir.path().join("hashing_passwords.py"), HASHES).expect("write the module");
    let ini = dir.path().join("config.ini");
    if let Some(text) = existing {
        std::fs::write(&ini, text).expect("write the existing file");
    }
    let script = include_str!("../src/configmap/tautulli-credentials.py");
    let start = || {
        let status = Command::new("python3")
            .args(["-B", "-c", script])
            .env("TAUTULLI_LIB", dir.path())
            .env("TAUTULLI_CONFIG", &ini)
            .env("TAUTULLI_USERNAME", username)
            .env("TAUTULLI_PASSWORD", password)
            .status()
            .expect("run the script");
        assert!(status.success(), "{status}");
        std::fs::read_to_string(&ini).expect("read the file")
    };
    let first = start();
    assert_eq!(start(), first, "a second run changes nothing");
    first
}

#[test]
fn a_new_file_holds_the_login() {
    assert_eq!(
        run(None, "admin", "secret"),
        "[General]\nhttp_username = admin\nhttp_password = H$secret\n\
         http_hash_password = 1\nhttp_hashed_password = 1\nhttp_generated_password = \"\"\n"
    );
}

#[test]
fn the_other_lines_stay_and_the_old_login_goes() {
    let text = run(
        Some(
            "[General]\nhttp_username = old\nhttp_password = H$old\nhttp_port = 8181\n\
             [PMS]\nhttp_username = other\n",
        ),
        "admin",
        "secret",
    );
    assert!(
        text.contains("http_port = 8181\n[PMS]\nhttp_username = other\n"),
        "{text}"
    );
    assert!(!text.contains("H$old"), "{text}");
    assert_eq!(text.matches("http_password =").count(), 1, "{text}");
}

#[test]
fn a_name_with_a_comment_character_is_quoted() {
    let text = run(None, "a #1, b", "secret");
    assert!(text.contains("http_username = \"a #1, b\"\n"), "{text}");
}

#[test]
fn a_tautulli_with_an_account_runs_the_script() {
    let mut app = ServarrApp::new(
        "tautulli",
        ServarrAppSpec {
            app: AppType::Tautulli,
            admin_credentials: Some(AdminCredentialsSpec {
                secret_name: "admin".into(),
            }),
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some("uid-tautulli".into());
    let deployment = servarr_resources::deployment::build(&app, &Default::default())
        .expect("build the deployment");
    let pod = deployment.spec.and_then(|s| s.template.spec).expect("pod");
    let names: Vec<String> = pod
        .init_containers
        .unwrap_or_default()
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert!(
        names.contains(&"tautulli-credentials".to_string()),
        "{names:?}"
    );
    let map = servarr_resources::configmap::build(&app).expect("ConfigMap");
    assert!(
        map.data
            .unwrap_or_default()
            .contains_key("tautulli-credentials.py")
    );
}

/// The value that a reader of config.ini gets.
fn unquoted(value: &str) -> &str {
    for mark in ['"', '\''] {
        if value.len() >= 2 && value.starts_with(mark) && value.ends_with(mark) {
            return &value[1..value.len() - 1];
        }
    }
    value
}

proptest::proptest! {
    // Each case starts Python twice, so the count stays low.
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(24))]

    #[test]
    fn each_name_reads_back_and_the_other_keys_stay(
        name in "[a-zA-Z0-9 #,.'=_-]{1,20}",
        port in 1..65535_u16,
    ) {
        let existing = format!("[General]\nhttp_port = {port}\n");
        let text = run(Some(&existing), &name, "secret");
        let found = text
            .lines()
            .find_map(|l| l.strip_prefix("http_username = "))
            .expect("http_username");
        proptest::prop_assert_eq!(unquoted(found), name.as_str());
        let kept = format!("http_port = {port}\n");
        proptest::prop_assert!(text.contains(&kept), "{}", text);
    }
}

#[test]
fn an_image_without_the_hash_module_does_not_start_open() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let status = Command::new("python3")
        .args([
            "-B",
            "-c",
            include_str!("../src/configmap/tautulli-credentials.py"),
        ])
        .env("TAUTULLI_LIB", dir.path())
        .env("TAUTULLI_CONFIG", dir.path().join("config.ini"))
        .env("TAUTULLI_USERNAME", "admin")
        .env("TAUTULLI_PASSWORD", "secret")
        .status()
        .expect("run the script");
    assert_eq!(status.code(), Some(1), "{status}");
    assert!(!dir.path().join("config.ini").exists());
}
