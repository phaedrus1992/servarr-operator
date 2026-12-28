//! SABnzbd accepts the Service names that the operator calls it by (#1172).

use std::process::Command;

use servarr_crds::{AppType, NfsMount, PersistenceSpec, ServarrApp, ServarrAppSpec};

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

#[test]
fn a_name_that_leaves_the_spec_leaves_the_file() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let ini = dir.path().join("sabnzbd.ini");
    std::fs::write(&ini, "[misc]\nhost_whitelist = by-hand, \n").expect("write");
    let script = include_str!("../src/configmap/sabnzbd-whitelist.sh").replace(
        "INI_FILE=/config/sabnzbd.ini",
        &format!("INI_FILE='{}'", ini.display()),
    );
    for wanted in ["sab, old.example", "sab"] {
        let status = Command::new("sh")
            .args(["-c", &script, "whitelist", wanted])
            .status()
            .expect("run the script");
        assert!(status.success(), "{status}");
    }
    let text = std::fs::read_to_string(&ini).expect("read");
    assert_eq!(text, "[misc]\nhost_whitelist = by-hand, sab, \n");
}

/// The names of the `host_whitelist` line.
fn names(text: &str) -> Vec<String> {
    let line = text
        .lines()
        .find_map(|l| l.strip_prefix("host_whitelist ="))
        .expect("host_whitelist");
    line.split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(String::from)
        .collect()
}

proptest::proptest! {
    // Each case starts a shell twice, so the count stays low.
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(32))]

    #[test]
    fn each_name_is_in_the_list_once(
        old in proptest::collection::vec("[a-c.]{1,4}", 0..5),
        wanted in proptest::collection::vec("[a-c.]{1,4}", 1..5),
    ) {
        let existing = format!("[misc]\nhost_whitelist = {}\n", old.join(", "));
        let found = names(&run(Some(&existing), &wanted.join(", ")));
        for name in old.iter().chain(&wanted) {
            proptest::prop_assert_eq!(found.iter().filter(|n| *n == name).count(), 1);
        }
    }
}

#[test]
fn an_nfs_config_is_what_the_init_container_mounts() {
    let mut app = ServarrApp::new(
        "sab",
        ServarrAppSpec {
            app: AppType::Sabnzbd,
            persistence: Some(PersistenceSpec {
                volumes: vec![],
                nfs_mounts: vec![NfsMount {
                    name: "settings".into(),
                    server: "nas".into(),
                    path: "/sab".into(),
                    mount_path: "/config".into(),
                    ..Default::default()
                }],
                removed_default_volumes: vec!["config".into()],
            }),
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some("uid-sab".into());
    let deployment = servarr_resources::deployment::build(&app, &Default::default())
        .expect("build the deployment");
    let spec = deployment.spec.expect("spec");
    assert_eq!(
        spec.strategy.and_then(|s| s.type_).as_deref(),
        Some("Recreate")
    );
    let pod = spec.template.spec.expect("pod");
    let volumes: Vec<String> = pod
        .volumes
        .unwrap_or_default()
        .into_iter()
        .map(|v| v.name)
        .collect();
    let init = pod
        .init_containers
        .unwrap_or_default()
        .into_iter()
        .find(|c| c.name == "apply-whitelist")
        .expect("apply-whitelist");
    for mount in init.volume_mounts.unwrap_or_default() {
        assert!(volumes.contains(&mount.name), "{}: {volumes:?}", mount.name);
    }
}

#[test]
fn the_init_container_runs_as_the_app_user() {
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
    let security = pod
        .init_containers
        .unwrap_or_default()
        .into_iter()
        .find(|c| c.name == "apply-whitelist")
        .and_then(|c| c.security_context)
        .expect("security context");
    assert!(security.run_as_user.is_some_and(|uid| uid != 0));
}

#[test]
fn a_name_that_the_user_typed_stays_after_the_list_drops_it() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let ini = dir.path().join("sabnzbd.ini");
    std::fs::write(&ini, "[misc]\nhost_whitelist = mine, \n").expect("write the file");
    let script = include_str!("../src/configmap/sabnzbd-whitelist.sh").replace(
        "INI_FILE=/config/sabnzbd.ini",
        &format!("INI_FILE='{}'", ini.display()),
    );
    for wanted in ["mine, sab", "mine, sab", "other"] {
        let status = Command::new("sh")
            .args(["-c", &script, "whitelist", wanted])
            .status()
            .expect("run the script");
        assert!(status.success(), "{status}");
    }
    let text = std::fs::read_to_string(&ini).expect("read the file");
    assert_eq!(text, "[misc]\nhost_whitelist = mine, other, \n");
}

/// The names in the file after one run of the script for each list of `runs`.
fn after_runs(typed: &[String], runs: &[Vec<String>]) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temporary directory");
    let ini = dir.path().join("sabnzbd.ini");
    let existing = format!("[misc]\nhost_whitelist = {}\n", typed.join(", "));
    std::fs::write(&ini, existing).expect("write the file");
    let script = include_str!("../src/configmap/sabnzbd-whitelist.sh").replace(
        "INI_FILE=/config/sabnzbd.ini",
        &format!("INI_FILE='{}'", ini.display()),
    );
    for wanted in runs {
        let status = Command::new("sh")
            .args(["-c", &script, "whitelist", &wanted.join(", ")])
            .status()
            .expect("run the script");
        assert!(status.success(), "{status}");
    }
    names(&std::fs::read_to_string(&ini).expect("read the file"))
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(24))]

    #[test]
    fn a_typed_name_stays_and_a_dropped_name_goes(
        typed in proptest::collection::vec("[a-c]{1,2}", 0..3),
        runs in proptest::collection::vec(proptest::collection::vec("[a-d]{1,2}", 1..4), 1..4),
    ) {
        let found = after_runs(&typed, &runs);
        let wanted = runs.last().expect("one run or more");
        for name in typed.iter().chain(wanted) {
            proptest::prop_assert!(found.contains(name), "{name} is not in {found:?}");
        }
        for name in &found {
            proptest::prop_assert!(typed.contains(name) || wanted.contains(name), "{name} stays");
        }
    }
}

#[test]
fn a_directory_that_cannot_be_written_names_the_user_that_needs_it() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("temporary directory");
    let locked = dir.path().join("locked");
    std::fs::create_dir(&locked).expect("make the directory");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).expect("lock it");
    let script = include_str!("../src/configmap/sabnzbd-whitelist.sh").replace(
        "INI_FILE=/config/sabnzbd.ini",
        &format!("INI_FILE='{}'", locked.join("sabnzbd.ini").display()),
    );
    let output = Command::new("sh")
        .args(["-c", &script, "whitelist", "sab"])
        .output()
        .expect("run the script");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).expect("unlock it");

    assert_eq!(output.status.code(), Some(1));
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("Give it to uid"), "{message}");
}
