//! Deployment builder tests for the SSH bastion app.

use k8s_openapi::api::apps::v1::Deployment;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use servarr_crds::*;

/// Build with no image overrides.
fn build_deployment(app: &ServarrApp) -> Deployment {
    servarr_resources::deployment::build(app, &std::collections::HashMap::new()).unwrap()
}

#[test]
fn test_deployment_ssh_bastion_shell_package_installed() {
    // A user with /bin/bash should trigger apk add bash in the patch-entry script.
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion".into()),
            namespace: Some("infra".into()),
            uid: Some("uid-ssh-shell-pkg".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![SshUser {
                    restricted_rsync: None,
                    name: "alice".into(),
                    uid: 1001,
                    gid: 1001,
                    mode: SshMode::Shell,
                    shell: Some("/bin/bash".into()),
                    public_keys: String::new(),
                }],
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    };

    let deploy = build_deployment(&app);
    let pod_spec = deploy.spec.unwrap().template.spec.unwrap();
    let init = pod_spec.init_containers.as_ref().unwrap();
    let patch = init.iter().find(|c| c.name == "patch-entry").unwrap();
    let script = patch.command.as_ref().unwrap().last().unwrap();
    assert!(
        script.contains("apk add"),
        "patch-entry should install packages"
    );
    assert!(
        script.contains("bash"),
        "patch-entry should install bash for /bin/bash users"
    );
    // A failed install must stop the init with the cause, not continue silently (#857).
    assert!(
        !script.contains("|| true"),
        "a failed shell install must not be swallowed"
    );
    assert!(
        script.contains("apk add failed") && script.contains("exit 1"),
        "a failed shell install must exit with the cause"
    );
}

#[test]
fn test_deployment_ssh_bastion_default_shell_no_install() {
    // Users with no shell (defaults to /bin/sh) must NOT trigger apk installs.
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion".into()),
            namespace: Some("infra".into()),
            uid: Some("uid-ssh-sh-pkg".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![SshUser {
                    restricted_rsync: None,
                    name: "bob".into(),
                    uid: 1002,
                    gid: 1002,
                    mode: SshMode::Shell,
                    shell: None,
                    public_keys: String::new(),
                }],
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    };

    let deploy = build_deployment(&app);
    let pod_spec = deploy.spec.unwrap().template.spec.unwrap();
    let init = pod_spec.init_containers.as_ref().unwrap();
    let patch = init.iter().find(|c| c.name == "patch-entry").unwrap();
    let script = patch.command.as_ref().unwrap().last().unwrap();
    assert!(
        !script.contains("apk add --no-cache bash")
            && !script.contains("apk add --no-cache zsh")
            && !script.contains("apk add --no-cache fish"),
        "patch-entry must not install shell packages when all users use /bin/sh"
    );
}

fn jump_host(modes: &[(&str, SshMode)]) -> ServarrApp {
    let users = modes
        .iter()
        .map(|(name, mode)| SshUser {
            restricted_rsync: None,
            name: (*name).into(),
            uid: 1000,
            gid: 1000,
            mode: mode.clone(),
            public_keys: format!("ssh-ed25519 AAAA {name}"),
            ..Default::default()
        })
        .collect();
    ServarrApp {
        metadata: k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta {
            name: Some("jump".into()),
            namespace: Some("media".into()),
            uid: Some("uid-1".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users,
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    }
}

#[test]
fn a_non_shell_user_gets_no_account_key_or_home() {
    for mode in [
        SshMode::Sftp,
        SshMode::Scp,
        SshMode::Rsync,
        SshMode::RestrictedRsync,
    ] {
        let app = jump_host(&[("admin", SshMode::Shell), ("syncer", mode.clone())]);
        let deployment =
            servarr_resources::deployment::build(&app, &Default::default()).expect("deployment");
        let pod = serde_json::to_string(&deployment).expect("pod");
        assert!(!pod.contains("syncer"), "{mode:?}: {pod}");
        assert!(pod.contains("ssh-home-admin"), "{pod}");

        let keys = servarr_resources::secret::build_authorized_keys(&app)
            .and_then(|s| s.data)
            .expect("keys");
        assert_eq!(keys.keys().collect::<Vec<_>>(), ["admin"], "{mode:?}");

        let claims = servarr_resources::pvc::build_all(&app, None).expect("claims");
        assert!(
            !claims.claim_names.iter().any(|c| c.contains("syncer")),
            "{mode:?}: {:?}",
            claims.claim_names
        );
    }
}

#[test]
fn bastion_always_allows_tcp_forwarding() {
    let app = jump_host(&[("admin", SshMode::Shell)]);
    let deployment =
        servarr_resources::deployment::build(&app, &Default::default()).expect("deployment");
    let pod = deployment.spec.and_then(|s| s.template.spec).expect("pod");
    let env: Vec<(&str, &str)> = pod.containers[0]
        .env
        .iter()
        .flatten()
        .filter_map(|e| Some((e.name.as_str(), e.value.as_deref()?)))
        .collect();
    assert!(env.contains(&("TCP_FORWARDING", "true")), "{env:?}");
    assert!(
        !env.iter().any(|(name, _)| *name == "GATEWAY_PORTS"),
        "{env:?}"
    );
}

#[test]
fn test_deployment_ssh_bastion_init_containers() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion".into()),
            namespace: Some("infra".into()),
            uid: Some("uid-ssh-deploy".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![SshUser {
                    restricted_rsync: None,
                    name: "backup".into(),
                    uid: 1000,
                    gid: 1000,
                    mode: SshMode::Shell,
                    shell: None,
                    public_keys: "ssh-ed25519 AAAA".into(),
                }],
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    };

    let deploy = build_deployment(&app);
    let pod_spec = deploy.spec.unwrap().template.spec.unwrap();

    // Should have init containers: generate-host-keys, copy-authorized-keys, and patch-entry.
    // copy-authorized-keys stages the Secret (world-writable tmpfs) into an emptyDir with
    // correct permissions so sshd StrictModes accepts the directory.
    let init = pod_spec.init_containers.as_ref().unwrap();
    assert!(
        init.iter().any(|c| c.name == "generate-host-keys"),
        "SSH bastion should have generate-host-keys init container"
    );
    assert!(
        init.iter().any(|c| c.name == "copy-authorized-keys"),
        "SSH bastion should have copy-authorized-keys init container"
    );
    // Script must dereference symlinks (POSIX cp without -r), not copy them as-is (BusyBox cp -r
    // preserves symlinks from secret mounts → broken symlinks in the emptyDir).
    let copy_script = init
        .iter()
        .find(|c| c.name == "copy-authorized-keys")
        .and_then(|c| c.command.as_ref())
        .and_then(|cmd| cmd.last())
        .expect("copy-authorized-keys must have a shell script as its last command arg");
    assert!(
        !copy_script.contains("cp -r"),
        "copy-authorized-keys script must not use 'cp -r' (BusyBox preserves symlinks from \
         secret mounts); use a for-loop with non-recursive cp to dereference them"
    );
    assert!(
        copy_script.contains("for f in /etc/authorized_keys.src/*"),
        "copy-authorized-keys script must iterate files and dereference symlinks via plain cp"
    );
    assert!(
        init.iter().any(|c| c.name == "patch-entry"),
        "SSH bastion should have patch-entry init container"
    );

    let container = &pod_spec.containers[0];
    let mounts = container.volume_mounts.as_ref().unwrap();

    // authorized-keys-src: Secret staged at a separate path, read-only
    let src_mount = mounts
        .iter()
        .find(|m| m.name == "authorized-keys-src")
        .expect("SSH bastion should have authorized-keys-src volume mount");
    assert_eq!(src_mount.mount_path, "/etc/authorized_keys.src");
    assert_eq!(
        src_mount.read_only,
        Some(true),
        "Secret staging mount must be read-only"
    );

    // authorized-keys: emptyDir populated by copy-authorized-keys init container, writable
    let ak_mount = mounts
        .iter()
        .find(|m| m.name == "authorized-keys")
        .expect("SSH bastion should have authorized-keys directory volume mount");
    assert_eq!(
        ak_mount.mount_path, "/etc/authorized_keys",
        "authorized-keys should mount at /etc/authorized_keys"
    );
    assert!(
        !ak_mount.read_only.unwrap_or(false),
        "authorized-keys emptyDir must be writable so init container can populate it"
    );
    assert!(
        ak_mount.sub_path.is_none(),
        "authorized-keys must be a directory mount, not a subPath file"
    );

    // Volumes should include authorized-keys-src secret, authorized-keys emptyDir
    let volumes = pod_spec.volumes.as_ref().unwrap();
    assert!(
        volumes.iter().any(|v| v.name == "authorized-keys-src"),
        "Should have authorized-keys-src Secret volume"
    );
    assert!(
        volumes.iter().any(|v| v.name == "authorized-keys"),
        "Should have authorized-keys emptyDir volume"
    );

    // args should include -p with the SSH port so sshd listens on the right port
    let args = container
        .args
        .as_ref()
        .expect("SSH bastion should have args");
    let p_idx = args
        .iter()
        .position(|a| a == "-p")
        .expect("args should include -p flag");
    assert!(
        p_idx + 1 < args.len(),
        "args should have a port value after -p"
    );
}

#[test]
fn a_shell_user_with_an_unsafe_name_gets_no_account() {
    let user = servarr_crds::SshUser {
        name: "a;id".into(),
        ..Default::default()
    };
    let (kept, skipped) = servarr_resources::ssh_bastion::shell_users(std::slice::from_ref(&user));
    assert!(kept.is_empty());
    assert_eq!(skipped, ["a;id"]);
}

#[test]
fn a_shell_user_with_an_unsafe_shell_gets_no_account() {
    let user = servarr_crds::SshUser {
        name: "alice".into(),
        shell: Some("/bin/sh:0".into()),
        ..Default::default()
    };
    let (kept, _) = servarr_resources::ssh_bastion::shell_users(std::slice::from_ref(&user));
    assert!(kept.is_empty());
}

proptest::proptest! {
    /// Each user is kept or named as skipped, and each kept user is a safe shell user.
    #[test]
    fn shell_users_loses_no_user(
        drawn in proptest::collection::vec(
            ("[a-z;]{1,6}", proptest::bool::ANY, proptest::option::of("/bin/[a-z:,]{1,4}")),
            0..6,
        ),
    ) {
        let users: Vec<servarr_crds::SshUser> = drawn
            .iter()
            .map(|(name, shell_mode, shell)| servarr_crds::SshUser {
                name: name.clone(),
                mode: if *shell_mode { SshMode::Shell } else { SshMode::Rsync },
                shell: shell.clone(),
                ..Default::default()
            })
            .collect();
        let (kept, skipped) = servarr_resources::ssh_bastion::shell_users(&users);
        proptest::prop_assert_eq!(kept.len() + skipped.len(), users.len());
        for user in kept {
            proptest::prop_assert_eq!(&user.mode, &SshMode::Shell);
            proptest::prop_assert!(!user.name.contains(';'));
            let shell = user.shell.as_deref().unwrap_or("/bin/sh");
            proptest::prop_assert!(!shell.contains([':', ',']), "{}", shell);
        }
    }
}

#[test]
fn the_home_folder_mode_changes_while_root_owns_it() {
    let app = ServarrApp {
        metadata: kube::api::ObjectMeta {
            name: Some("jump".into()),
            namespace: Some("infra".into()),
            uid: Some("uid-jump".into()),
            ..Default::default()
        },
        spec: servarr_crds::ServarrAppSpec {
            app: servarr_crds::AppType::SshBastion,
            app_config: Some(servarr_crds::AppConfig::SshBastion(
                servarr_crds::SshBastionConfig {
                    users: vec![servarr_crds::SshUser {
                        name: "admin".into(),
                        uid: 1000,
                        gid: 1000,
                        public_keys: "ssh-ed25519 AAAA admin".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            )),
            ..Default::default()
        },
        status: None,
    };
    let deployment =
        servarr_resources::deployment::build(&app, &Default::default()).expect("deployment");
    let pod = deployment.spec.and_then(|s| s.template.spec).expect("pod");
    let script = pod
        .init_containers
        .into_iter()
        .flatten()
        .find(|c| c.name == "setup-ssh-home")
        .and_then(|c| c.command)
        .and_then(|c| c.last().cloned())
        .expect("script");
    let at = |line: &str| {
        script
            .find(line)
            .unwrap_or_else(|| panic!("{line}: {script}"))
    };
    assert!(at("chown 0:0 /home/admin/.ssh") < at("chmod 700 /home/admin/.ssh"));
    assert!(at("chmod 700 /home/admin/.ssh") < at("chown 1000:1000 /home/admin/.ssh"));
}
