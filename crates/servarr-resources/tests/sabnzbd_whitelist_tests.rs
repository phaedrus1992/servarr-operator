//! SABnzbd accepts the Service names that the operator calls it by (#1172).

use std::process::Command;

use servarr_crds::{AppType, ServarrApp, ServarrAppSpec};

/// The file after two runs of the script, which must be equal.
fn run(existing: Option<&str>, wanted: &str) -> String {
    let dir = tempfile::tempdir().expect("temporary directory");
    let ini = dir.path().join("sabnzbd.ini");
    if let Some(text) = existing {
        std::fs::write(&ini, text).expect("write the existing file");
    }
    let script = include_str!("../src/configmap/sabnzbd-whitelist.sh").replace(
        "INI_FILE=/config/sabnzbd.ini",
        &format!("INI_FILE='{}'", ini.display()),
    );
    let start = || {
        let status = Command::new("sh")
            .args(["-c", &script, "whitelist", wanted])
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
fn a_new_file_holds_the_names() {
    assert_eq!(run(None, "a, b.ns"), "[misc]\nhost_whitelist = a, b.ns, \n");
}

#[test]
fn the_names_in_the_file_stay() {
    let text = run(
        Some("[misc]\nhost_whitelist = pod-1,\nport = 8080\n[logging]\n"),
        "sab, pod-1",
    );
    assert_eq!(
        text,
        "[misc]\nhost_whitelist = pod-1, sab, \nport = 8080\n[logging]\n"
    );
}

#[test]
fn a_misc_section_without_the_line_gets_one() {
    let text = run(Some("[misc]\nport = 8080\n[logging]\nx = 1\n"), "sab");
    assert_eq!(
        text,
        "[misc]\nport = 8080\nhost_whitelist = sab, \n[logging]\nx = 1\n"
    );
}

#[test]
fn a_file_without_a_misc_section_gets_one() {
    let text = run(Some("[logging]\nx = 1\n"), "sab");
    assert_eq!(text, "[logging]\nx = 1\n[misc]\nhost_whitelist = sab, \n");
}

#[test]
fn each_sabnzbd_gets_its_service_names() {
    let mut app = ServarrApp::new(
        "sab",
        ServarrAppSpec {
            app: AppType::Sabnzbd,
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some("uid-sab".into());
    let deployment = servarr_resources::deployment::build(&app, &Default::default())
        .expect("build the deployment");
    let pod = deployment.spec.and_then(|s| s.template.spec).expect("pod");
    let init = pod
        .init_containers
        .unwrap_or_default()
        .into_iter()
        .find(|c| c.name == "apply-whitelist")
        .expect("apply-whitelist");
    assert_eq!(
        init.command.unwrap_or_default().last().map(String::as_str),
        Some("sab, sab.media, sab.media.svc, sab.media.svc.cluster.local")
    );
    let map = servarr_resources::configmap::build(&app).expect("ConfigMap");
    assert!(
        map.data
            .unwrap_or_default()
            .contains_key("apply-whitelist.sh")
    );
}
