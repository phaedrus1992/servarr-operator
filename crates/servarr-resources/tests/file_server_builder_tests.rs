//! The pod, settings, and Secret of a `FileServer`.

use std::collections::HashMap;

use k8s_openapi::api::core::v1::{PodSpec, VolumeMount};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use servarr_crds::*;
use servarr_resources::{configmap, deployment, file_server, networkpolicy, secret, tcproute};

fn user(name: &str, uid: i64, folders: &[&str]) -> FileUser {
    FileUser {
        name: name.into(),
        uid,
        gid: 1000,
        public_keys: format!("ssh-ed25519 AAAA {name}"),
        folders: folders.iter().map(ToString::to_string).collect(),
        all_folders: false,
    }
}

fn nfs(name: &str) -> NfsMount {
    NfsMount {
        name: name.into(),
        server: "nas".into(),
        path: format!("/volume1/{name}"),
        mount_path: format!("/{name}"),
        read_only: true,
    }
}

fn app(users: Vec<FileUser>, nfs_mounts: Vec<NfsMount>) -> ServarrApp {
    ServarrApp {
        metadata: ObjectMeta {
            name: Some("sync".into()),
            namespace: Some("media".into()),
            uid: Some("uid-1".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::FileServer,
            persistence: Some(PersistenceSpec {
                nfs_mounts,
                ..Default::default()
            }),
            app_config: Some(AppConfig::FileServer(FileServerConfig {
                users,
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    }
}

fn settings(app: &ServarrApp) -> String {
    file_server::build_config(app)
        .and_then(|cm| cm.data)
        .and_then(|mut data| data.remove("10-servarr-files.conf"))
        .expect("settings")
}

fn pod(app: &ServarrApp) -> PodSpec {
    deployment::build(app, &HashMap::new())
        .expect("deployment")
        .spec
        .and_then(|s| s.template.spec)
        .expect("pod")
}

fn mounts(app: &ServarrApp) -> Vec<VolumeMount> {
    pod(app).containers[0]
        .volume_mounts
        .clone()
        .unwrap_or_default()
}

fn library_mounts(app: &ServarrApp) -> Vec<(String, String, Option<String>, Option<bool>)> {
    mounts(app)
        .into_iter()
        .filter(|m| m.name.starts_with("nfs-"))
        .map(|m| (m.mount_path, m.name, m.sub_path, m.read_only))
        .collect()
}

fn env(app: &ServarrApp, name: &str) -> Option<String> {
    pod(app).containers[0]
        .env
        .iter()
        .flatten()
        .find(|e| e.name == name)
        .and_then(|e| e.value.clone())
}

#[test]
fn settings_match_the_file_that_the_image_test_uses() {
    let users = vec![
        user("alice", 1000, &[]),
        user("bob", 1001, &[]),
        user("carol", 1002, &[]),
    ];
    assert_eq!(
        settings(&app(users, vec![])),
        include_str!("../../../images/file-server/testdata/10-servarr-files.conf")
    );
}

#[test]
fn settings_without_a_user_deny_everyone() {
    let text = settings(&app(vec![], vec![]));
    assert!(text.contains("DenyUsers *\n"), "{text}");
    assert!(!text.contains("AllowUsers"), "{text}");
}

#[test]
fn a_user_that_the_webhook_refuses_is_not_built() {
    let users = vec![
        user("eve\nMatch All", 1000, &[]),
        user("root", 1000, &[]),
        user("zed", 0, &[]),
        user("alice", 1001, &[]),
    ];
    let app = app(users, vec![]);
    assert!(settings(&app).contains("AllowUsers alice\n"));
    assert_eq!(
        env(&app, "SSH_USERS").as_deref(),
        Some("alice:1001:1000:/bin/sh")
    );
}

#[test]
fn each_folder_mount_is_read_only() {
    let app = app(
        vec![user("alice", 1000, &["movies", "tv/Taskmaster"])],
        vec![nfs("movies"), nfs("tv")],
    );
    assert_eq!(
        library_mounts(&app),
        [
            (
                "/srv/users/alice/movies".to_string(),
                "nfs-movies".to_string(),
                None,
                Some(true)
            ),
            (
                "/srv/users/alice/tv/Taskmaster".to_string(),
                "nfs-tv".to_string(),
                Some("Taskmaster".to_string()),
                Some(true)
            ),
        ]
    );
}

#[test]
fn a_folder_that_is_not_in_the_library_is_not_mounted() {
    let app = app(
        vec![user("alice", 1000, &["films", "movies/../tv", "host-keys"])],
        vec![nfs("movies")],
    );
    assert!(library_mounts(&app).is_empty());
}

#[test]
fn all_folders_mounts_every_library_mount_but_not_host_keys() {
    let mut alice = user("alice", 1000, &[]);
    alice.all_folders = true;
    let app = app(vec![alice], vec![nfs("movies"), nfs("tv")]);
    let paths: Vec<String> = library_mounts(&app).into_iter().map(|m| m.0).collect();
    assert_eq!(paths, ["/srv/users/alice/movies", "/srv/users/alice/tv"]);
    let keys: Vec<String> = mounts(&app)
        .into_iter()
        .filter(|m| m.name == "host-keys")
        .map(|m| m.mount_path)
        .collect();
    assert_eq!(keys, ["/etc/ssh/keys"]);
}

#[test]
fn all_folders_with_no_library_gives_no_mounts() {
    let mut alice = user("alice", 1000, &[]);
    alice.all_folders = true;
    assert!(library_mounts(&app(vec![alice], vec![])).is_empty());
}

#[test]
fn keys_and_settings_are_single_read_only_files() {
    let app = app(vec![user("alice", 1000, &[])], vec![]);
    let files: Vec<(String, Option<String>, Option<bool>)> = mounts(&app)
        .into_iter()
        .filter(|m| m.name != "host-keys")
        .map(|m| (m.mount_path, m.sub_path, m.read_only))
        .collect();
    assert_eq!(
        files,
        [
            (
                "/etc/ssh/sshd_config.d/10-servarr-files.conf".to_string(),
                Some("10-servarr-files.conf".to_string()),
                Some(true)
            ),
            (
                "/etc/authorized_keys/alice".to_string(),
                Some("alice".to_string()),
                Some(true)
            ),
        ]
    );
    let data = secret::build_authorized_keys(&app)
        .and_then(|s| s.data)
        .expect("keys");
    assert_eq!(data.keys().collect::<Vec<_>>(), ["alice"]);
}

#[test]
fn sshd_listens_on_both_ports() {
    let args = pod(&app(vec![], vec![])).containers[0]
        .args
        .clone()
        .expect("args");
    assert_eq!(
        args.join(" "),
        "/usr/sbin/sshd -D -e -f /etc/ssh/sshd_config -p 2222 -p 2223"
    );
}

#[test]
fn a_settings_change_changes_the_pod_template() {
    let one = app(vec![user("alice", 1000, &[])], vec![]);
    let two = app(vec![user("bob", 1000, &[])], vec![]);
    assert_ne!(
        deployment::config_checksum(&one),
        deployment::config_checksum(&two)
    );
    assert!(configmap::build(&one).is_none());
}

fn parent(section: &str) -> GatewayParentRef {
    GatewayParentRef {
        name: "gw".into(),
        section_name: section.into(),
        ..Default::default()
    }
}

#[test]
fn file_server_policy_has_no_egress() {
    let mut app = app(vec![], vec![nfs("movies")]);
    app.spec.network_policy_config = Some(NetworkPolicyConfig {
        allow_internet_egress: true,
        custom_egress_rules: vec![serde_json::json!({"ports": [{"port": 443}]})],
        ..Default::default()
    });
    let spec = networkpolicy::build(&app, Some("operators"))
        .expect("policy")
        .spec
        .expect("spec");
    assert_eq!(spec.egress, Some(vec![]));
    assert_eq!(spec.policy_types.expect("types"), ["Ingress", "Egress"]);
    let ingress = spec.ingress.expect("ingress");
    assert_eq!(ingress.len(), 1);
    let ports: Vec<String> = ingress[0]
        .ports
        .iter()
        .flatten()
        .filter_map(|p| p.port.as_ref())
        .map(|p| serde_json::to_string(p).expect("port"))
        .collect();
    assert_eq!(ports, ["2222", "2223"]);
}

fn routes(app: &ServarrApp) -> Vec<(String, i64, String)> {
    tcproute::build_all(app)
        .expect("routes")
        .iter()
        .map(|route| {
            (
                route.metadata.name.clone().expect("name"),
                route.data["spec"]["rules"][0]["backendRefs"][0]["port"]
                    .as_i64()
                    .expect("port"),
                route.data["spec"]["parentRefs"][0]["sectionName"]
                    .as_str()
                    .expect("section")
                    .to_string(),
            )
        })
        .collect()
}

#[test]
fn file_server_gets_one_route_per_port() {
    let mut app = app(vec![], vec![]);
    app.spec.gateway = Some(GatewaySpec {
        enabled: Some(true),
        parent_refs: vec![parent("rsync")],
        ..Default::default()
    });
    assert_eq!(
        routes(&app),
        [("sync".to_string(), 2222, "rsync".to_string())]
    );

    let Some(AppConfig::FileServer(ref mut config)) = app.spec.app_config else {
        panic!("file server config");
    };
    config.sftp_parent_refs = vec![parent("sftp")];
    assert_eq!(
        routes(&app),
        [
            ("sync".to_string(), 2222, "rsync".to_string()),
            ("sync-sftp".to_string(), 2223, "sftp".to_string()),
        ]
    );

    app.spec.gateway = None;
    assert!(routes(&app).is_empty());
}

#[test]
fn the_sftp_route_names_the_sftp_port_when_the_service_has_one_port() {
    let mut app = app(vec![], vec![]);
    app.spec.service = serde_json::from_value(serde_json::json!({
        "ports": [{ "name": "rsync", "port": 3000 }],
    }))
    .expect("service");
    app.spec.gateway = serde_json::from_value(serde_json::json!({
        "enabled": true,
        "parentRefs": [{ "name": "public" }],
    }))
    .expect("gateway");
    app.spec.app_config = Some(AppConfig::FileServer(
        serde_json::from_value(serde_json::json!({ "sftpParentRefs": [{ "name": "public" }] }))
            .expect("config"),
    ));
    let routes = servarr_resources::tcproute::build_all(&app).expect("routes");
    let ports: Vec<_> = routes
        .iter()
        .map(|r| r.data["spec"]["rules"][0]["backendRefs"][0]["port"].clone())
        .collect();
    assert_eq!(ports, [3000, 2223]);
}

#[test]
fn a_file_server_with_no_app_config_lets_no_user_in() {
    let mut app = app(vec![], vec![]);
    app.spec.app_config = None;
    let config = file_server::build_config(&app).expect("sshd settings");
    let data = config.data.expect("data");
    assert!(data["10-servarr-files.conf"].contains("DenyUsers *"));
}

proptest::proptest! {
    /// Each buildable user gets one block per port, and no other user gets one.
    #[test]
    fn sshd_settings_hold_two_blocks_for_each_buildable_user(
        uids in proptest::collection::vec(0i64..3000, 0..6),
    ) {
        let users: Vec<FileUser> = uids
            .iter()
            .enumerate()
            .map(|(i, uid)| user(&format!("u{i}"), *uid, &[]))
            .collect();
        let names: Vec<String> = users
            .iter()
            .filter(|u| u.is_buildable())
            .map(|u| u.name.clone())
            .collect();
        let config = file_server::build_config(&app(users, vec![])).expect("sshd settings");
        let conf = &config.data.expect("data")["10-servarr-files.conf"];
        let blocks = conf.lines().filter(|l| l.starts_with("Match ")).count();
        proptest::prop_assert_eq!(blocks, names.len() * 2);
        let allowed = if names.is_empty() {
            "DenyUsers *".to_string()
        } else {
            format!("AllowUsers {}", names.join(" "))
        };
        proptest::prop_assert!(conf.lines().any(|l| l == allowed), "{}", conf);
    }
}

#[test]
fn a_user_with_no_key_line_gets_no_account() {
    let mut no_key = user("bob", 1001, &[]);
    no_key.public_keys = "  \n# old key\n".into();
    let app = app(vec![user("alice", 1000, &[]), no_key], vec![]);
    let config = file_server::build_config(&app).expect("sshd settings");
    let conf = &config.data.expect("data")["10-servarr-files.conf"];
    assert!(conf.lines().any(|l| l == "AllowUsers alice"), "{conf}");
    assert_eq!(file_server::skipped(&app), ["bob"]);
}

/// Runs the script of the host key step on a folder whose keys have the mode that
/// `fsGroup` gives them, and returns the modes that `sshd` then finds.
fn private_key_modes(app: &ServarrApp, content: &str) -> Vec<u32> {
    use std::os::unix::fs::PermissionsExt;

    let init = pod(app).init_containers.unwrap_or_default();
    let step = init
        .iter()
        .find(|c| c.name == "generate-host-keys")
        .expect("generate-host-keys init container");
    assert!(
        step.volume_mounts
            .iter()
            .flatten()
            .any(|m| m.name == "host-keys" && m.mount_path == "/etc/ssh/keys")
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let keys = ["rsa", "ecdsa", "ed25519"].map(|t| dir.path().join(format!("ssh_host_{t}_key")));
    for key in &keys {
        std::fs::write(key, content).expect("write");
        std::fs::set_permissions(key, std::fs::Permissions::from_mode(0o660)).expect("chmod");
    }
    let script = step
        .command
        .as_ref()
        .and_then(|c| c.last())
        .expect("script")
        .replace("/etc/ssh/keys", dir.path().to_str().expect("utf-8 path"));
    let status = std::process::Command::new("/bin/sh")
        .args(["-c", &script])
        .status()
        .expect("sh");
    assert!(status.success(), "the script failed: {status}");
    for key in &keys {
        let size = std::fs::metadata(key).expect("stat").len();
        assert!(size > 0, "{} is empty", key.display());
    }
    keys.iter()
        .map(|k| std::fs::metadata(k).expect("stat").permissions().mode() & 0o777)
        .collect()
}

#[test]
fn private_host_keys_are_readable_by_the_owner_only_at_start() {
    let app = app(vec![user("alice", 1000, &["movies"])], vec![nfs("movies")]);
    assert_eq!(private_key_modes(&app, "key"), [0o600; 3]);
}

#[test]
fn the_jump_host_sets_the_key_modes_too() {
    let mut jump_host = app(vec![], vec![]);
    jump_host.spec.app = AppType::SshBastion;
    jump_host.spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig::default()));
    assert_eq!(private_key_modes(&jump_host, "key"), [0o600; 3]);
}

/// A first start that stopped early leaves an empty key, which `sshd` cannot read.
#[test]
fn an_empty_key_is_made_again() {
    let app = app(vec![user("alice", 1000, &["movies"])], vec![nfs("movies")]);
    assert_eq!(private_key_modes(&app, ""), [0o600; 3]);
}

#[test]
fn a_removed_host_key_volume_leaves_no_step_that_mounts_it() {
    let mut app = app(vec![user("alice", 1000, &["movies"])], vec![nfs("movies")]);
    if let Some(persistence) = app.spec.persistence.as_mut() {
        persistence.removed_default_volumes = vec![HOST_KEYS_VOLUME.into()];
    }
    let pod = pod(&app);
    let volumes: Vec<String> = pod
        .volumes
        .iter()
        .flatten()
        .map(|v| v.name.clone())
        .collect();
    for container in pod.init_containers.iter().flatten().chain(&pod.containers) {
        for mount in container.volume_mounts.iter().flatten() {
            assert!(
                volumes.contains(&mount.name),
                "no volume for {}",
                mount.name
            );
        }
    }
}
