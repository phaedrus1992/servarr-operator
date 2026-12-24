use k8s_openapi::api::apps::v1::Deployment;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use servarr_crds::*;

fn make_app(app_type: AppType) -> ServarrApp {
    ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("test-uid-123".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: app_type,
            ..Default::default()
        },
        status: None,
    }
}

/// Build with no image overrides — the common case across most tests here.
fn build_deployment(app: &ServarrApp) -> Deployment {
    servarr_resources::deployment::build(app, &std::collections::HashMap::new()).unwrap()
}

#[test]
fn test_deployment_builder_sonarr() {
    let app = make_app(AppType::Sonarr);
    let deploy = build_deployment(&app);

    assert_eq!(deploy.metadata.name.as_deref(), Some("test-app"));
    assert_eq!(deploy.metadata.namespace.as_deref(), Some("media"));

    let spec = deploy.spec.unwrap();
    assert_eq!(spec.replicas, Some(1));

    let pod_spec = spec.template.spec.unwrap();
    assert_eq!(pod_spec.containers.len(), 1);

    let container = &pod_spec.containers[0];
    assert_eq!(container.name, "sonarr");
    let sonarr_defaults = AppDefaults::try_for_app(&AppType::Sonarr).expect("sonarr defaults");
    let expected_sonarr_image = format!(
        "{}:{}",
        sonarr_defaults.image.repository, sonarr_defaults.image.tag
    );
    assert_eq!(
        container.image.as_deref(),
        Some(expected_sonarr_image.as_str())
    );

    // Check PUID/PGID env vars for LinuxServer
    let env = container.env.as_ref().unwrap();
    assert!(env.iter().any(|e| e.name == "PUID"));
    assert!(env.iter().any(|e| e.name == "PGID"));
    assert!(env.iter().any(|e| e.name == "TZ"));

    // Check ports
    let ports = container.ports.as_ref().unwrap();
    assert_eq!(ports.len(), 1);
    assert_eq!(ports[0].container_port, 8989);

    // Check volume mounts (config + downloads)
    let mounts = container.volume_mounts.as_ref().unwrap();
    assert!(
        mounts
            .iter()
            .any(|m| m.name == "config" && m.mount_path == "/config")
    );
    assert!(
        mounts
            .iter()
            .any(|m| m.name == "downloads" && m.mount_path == "/downloads")
    );

    // Check security context
    let sec = container.security_context.as_ref().unwrap();
    assert_eq!(sec.run_as_non_root, Some(false));
    assert_eq!(sec.allow_privilege_escalation, Some(false));

    // Check pod security
    let pod_sec = pod_spec.security_context.as_ref().unwrap();
    assert_eq!(pod_sec.fs_group, Some(65534));

    // No init containers for standard apps
    assert!(pod_spec.init_containers.is_none());
}

#[test]
fn test_deployment_builder_maintainerr_nonroot() {
    let app = make_app(AppType::Maintainerr);
    let deploy = build_deployment(&app);

    let pod_spec = deploy.spec.unwrap().template.spec.unwrap();
    let container = &pod_spec.containers[0];

    let maintainerr_defaults =
        AppDefaults::try_for_app(&AppType::Maintainerr).expect("maintainerr defaults");
    let expected_maintainerr_image = format!(
        "{}:{}",
        maintainerr_defaults.image.repository, maintainerr_defaults.image.tag
    );
    assert_eq!(
        container.image.as_deref(),
        Some(expected_maintainerr_image.as_str())
    );

    let sec = container.security_context.as_ref().unwrap();
    assert_eq!(sec.run_as_non_root, Some(true));
    assert_eq!(sec.run_as_user, Some(65534));

    // NonRoot apps don't get PUID/PGID
    let env = container.env.as_ref().unwrap();
    assert!(!env.iter().any(|e| e.name == "PUID"));

    // DATA_DIR defaults to /opt/data when no config volume is specified
    let data_dir = env.iter().find(|e| e.name == "DATA_DIR").unwrap();
    assert_eq!(data_dir.value.as_deref(), Some("/opt/data"));
}

#[test]
fn test_deployment_builder_maintainerr_data_dir_follows_mount() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("maintainerr".into()),
            namespace: Some("media".into()),
            uid: Some("test-uid-mtr".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Maintainerr,
            persistence: Some(PersistenceSpec {
                volumes: vec![PvcVolume {
                    name: "config".into(),
                    mount_path: "/custom/data".into(),
                    existing_claim_name: Some("maintainerr-config".into()),
                    allow_cluster_default: false,
                    access_mode: "ReadWriteOnce".into(),
                    storage_class: String::new(),
                    size: String::new(),
                }],
                nfs_mounts: vec![],
                ..Default::default()
            }),
            ..Default::default()
        },
        status: None,
    };
    let deploy = build_deployment(&app);
    let container = &deploy.spec.unwrap().template.spec.unwrap().containers[0];
    let env = container.env.as_ref().unwrap();
    let data_dir = env.iter().find(|e| e.name == "DATA_DIR").unwrap();
    assert_eq!(data_dir.value.as_deref(), Some("/custom/data"));
}

#[test]
fn test_deployment_transmission_probe_uses_localhost_without_credentials() {
    // A Transmission RPC whitelist rejects an HTTP probe from the node, and an image can
    // enable auth without the operator supplying credentials (#879).
    let app = make_app(AppType::Transmission);
    let deploy = build_deployment(&app);
    let pod = deploy.spec.unwrap().template.spec.unwrap();
    let container = &pod.containers[0];
    let startup = container.startup_probe.as_ref().expect("startup probe");
    let exec = startup.exec.as_ref().expect("exec probe");
    let script = exec.command.as_ref().unwrap().join(" ");
    assert!(script.contains("curl -sf http://localhost:9091/"));
    assert!(!script.contains("-u "));
}

#[test]
fn test_deployment_transmission_probe_sends_credentials_when_given() {
    let mut app = make_app(AppType::Transmission);
    app.spec.admin_credentials = Some(servarr_crds::AdminCredentialsSpec {
        secret_name: "tx-admin".into(),
    });
    let deploy = build_deployment(&app);
    let pod = deploy.spec.unwrap().template.spec.unwrap();
    let startup = pod.containers[0]
        .startup_probe
        .as_ref()
        .expect("startup probe");
    let script = startup
        .exec
        .as_ref()
        .expect("exec probe")
        .command
        .as_ref()
        .unwrap()
        .join(" ");
    assert!(script.contains(r#"-u "$USER:$PASS""#));
}

#[test]
fn test_deployment_builder_transmission() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("transmission".into()),
            namespace: Some("media".into()),
            uid: Some("test-uid-456".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Transmission,
            app_config: Some(AppConfig::Transmission(TransmissionConfig {
                peer_port: Some(PeerPortConfig {
                    port: 51413,
                    host_port: true,
                    ..Default::default()
                }),
                auth: Some(TransmissionAuth {
                    secret_name: "tx-auth".into(),
                }),
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    };

    let deploy = build_deployment(&app);
    let pod_spec = deploy.spec.unwrap().template.spec.unwrap();
    let container = &pod_spec.containers[0];

    // Check peer ports added
    let ports = container.ports.as_ref().unwrap();
    assert!(ports.iter().any(|p| p.name.as_deref() == Some("peer-tcp")));
    assert!(ports.iter().any(|p| p.name.as_deref() == Some("peer-udp")));

    // Check auth env from secret
    let env = container.env.as_ref().unwrap();
    let user_env = env.iter().find(|e| e.name == "USER").unwrap();
    assert!(user_env.value_from.is_some());

    // Check watch volume mount
    let mounts = container.volume_mounts.as_ref().unwrap();
    assert!(mounts.iter().any(|m| m.name == "watch"));

    // Check init container exists and runs as the app uid so it can read/write
    // settings.json after chown (DAC_OVERRIDE is dropped from capabilities).
    let init = pod_spec.init_containers.as_ref().unwrap();
    assert_eq!(init.len(), 1);
    assert_eq!(init[0].name, "apply-settings");
    let init_sec = init[0].security_context.as_ref().unwrap();
    assert_eq!(
        init_sec.run_as_user,
        Some(65534),
        "init container must run as app uid"
    );
    assert_eq!(
        init_sec.run_as_group,
        Some(65534),
        "init container must run as app gid"
    );

    // Check volumes include scripts ConfigMap
    let volumes = pod_spec.volumes.as_ref().unwrap();
    assert!(volumes.iter().any(|v| v.name == "scripts"));
    assert!(volumes.iter().any(|v| v.name == "watch"));
}

#[test]
fn test_service_builder() {
    let app = make_app(AppType::Radarr);
    let svc = servarr_resources::service::build(&app).unwrap();

    assert_eq!(svc.metadata.name.as_deref(), Some("test-app"));
    assert_eq!(svc.metadata.namespace.as_deref(), Some("media"));

    let spec = svc.spec.unwrap();
    assert_eq!(spec.type_.as_deref(), Some("ClusterIP"));

    let ports = spec.ports.unwrap();
    assert_eq!(ports.len(), 1);
    assert_eq!(ports[0].port, 7878);
}

#[test]
fn test_service_builder_name_override() {
    let mut app = make_app(AppType::Transmission);
    app.spec.service_name = Some("transmission".into());
    let svc = servarr_resources::service::build(&app).unwrap();

    // Service name uses the override...
    assert_eq!(svc.metadata.name.as_deref(), Some("transmission"));
    // ...but the selector still targets the app's own pods.
    let selector = svc.spec.unwrap().selector.unwrap();
    assert_eq!(
        selector
            .get("app.kubernetes.io/instance")
            .map(String::as_str),
        Some("test-app")
    );
}

#[test]
fn test_httproute_backend_uses_service_name_override() {
    let mut app = make_app(AppType::Sonarr);
    app.spec.service_name = Some("sonarr".into());
    app.spec.gateway = Some(GatewaySpec {
        enabled: Some(true),
        hosts: vec!["sonarr.example.com".into()],
        parent_refs: vec![GatewayParentRef {
            name: "gw".into(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let route = servarr_resources::httproute::build(&app).unwrap().unwrap();
    let backend = &route.data["spec"]["rules"][0]["backendRefs"][0]["name"];
    assert_eq!(backend, "sonarr");
    // Route object itself keeps the app name.
    assert_eq!(route.metadata.name.as_deref(), Some("test-app"));
}

#[test]
fn test_pvc_builder() {
    let app = make_app(AppType::Sonarr);
    let pvcs = servarr_resources::pvc::build_all(&app, None)
        .unwrap()
        .claims;

    assert_eq!(pvcs.len(), 2); // config + downloads

    let config_pvc = pvcs
        .iter()
        .find(|p| p.metadata.name.as_deref() == Some("test-app-config"));
    assert!(config_pvc.is_some());

    let downloads_pvc = pvcs
        .iter()
        .find(|p| p.metadata.name.as_deref() == Some("test-app-downloads"));
    assert!(downloads_pvc.is_some());
}

#[test]
fn test_pvc_builder_config_only() {
    let app = make_app(AppType::Prowlarr);
    let pvcs = servarr_resources::pvc::build_all(&app, None)
        .unwrap()
        .claims;
    assert_eq!(pvcs.len(), 1);
    assert_eq!(pvcs[0].metadata.name.as_deref(), Some("test-app-config"));
}

/// Regression test for #305: the `host-keys` PVC name and mount path are
/// invariant — they must survive both the no-override path and a persistence
/// override that replaces the volumes list with unrelated entries (as a
/// MediaStack's stack-wide `persistence.volumes` does for a bastion member
/// with no per-app override). Losing this PVC silently regenerates the
/// bastion's SSH host key, breaking every client's known_hosts entry.
#[test]
fn test_pvc_ssh_bastion_host_keys_survives_persistence_override() {
    let mut app = make_app(AppType::SshBastion);
    app.spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig::default()));
    app.spec.persistence = Some(PersistenceSpec {
        volumes: vec![PvcVolume {
            name: "config".into(),
            mount_path: "/config".into(),
            access_mode: "ReadWriteOnce".into(),
            size: "1Gi".into(),
            storage_class: "fast-ssd".into(),
            existing_claim_name: None,
            allow_cluster_default: false,
        }],
        nfs_mounts: vec![],
        ..Default::default()
    });

    let pvcs = servarr_resources::pvc::build_all(&app, None)
        .unwrap()
        .claims;
    let host_keys = pvcs
        .iter()
        .find(|p| p.metadata.name.as_deref() == Some("test-app-host-keys"))
        .expect("host-keys PVC must survive a persistence override");
    let spec = host_keys.spec.as_ref().unwrap();
    let storage = spec.resources.as_ref().unwrap().requests.as_ref().unwrap()["storage"]
        .0
        .as_str();
    assert_eq!(storage, "10Mi");

    let deploy = build_deployment(&app);
    let pod_spec = deploy.spec.unwrap().template.spec.unwrap();
    assert!(
        pod_spec
            .volumes
            .as_ref()
            .unwrap()
            .iter()
            .any(|v| v.name == "host-keys"),
        "Deployment pod spec must still mount host-keys, or the \
         generate-host-keys init container's volumeMount dangles"
    );
    let keygen = pod_spec
        .init_containers
        .as_ref()
        .unwrap()
        .iter()
        .find(|c| c.name == "generate-host-keys")
        .unwrap();
    assert!(
        keygen
            .volume_mounts
            .as_ref()
            .unwrap()
            .iter()
            .any(|m| m.name == "host-keys" && m.mount_path == "/etc/ssh/keys")
    );
}

#[test]
fn test_pvc_ssh_bastion_shell_mode_creates_home_pvcs() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion".into()),
            namespace: Some("infra".into()),
            uid: Some("uid-ssh-pvc".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![
                    SshUser {
                        name: "alice".into(),
                        uid: 1001,
                        gid: 1001,
                        mode: SshMode::Shell,
                        restricted_rsync: None,
                        shell: None,
                        public_keys: String::new(),
                    },
                    SshUser {
                        name: "bob".into(),
                        uid: 1002,
                        gid: 1002,
                        mode: SshMode::Shell,
                        restricted_rsync: None,
                        shell: None,
                        public_keys: String::new(),
                    },
                ],
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    };

    let pvcs = servarr_resources::pvc::build_all(&app, None)
        .unwrap()
        .claims;

    // host-keys PVC from app defaults + one per user
    assert!(
        pvcs.iter()
            .any(|p| p.metadata.name.as_deref() == Some("bastion-ssh-home-alice"))
    );
    assert!(
        pvcs.iter()
            .any(|p| p.metadata.name.as_deref() == Some("bastion-ssh-home-bob"))
    );

    let alice_pvc = pvcs
        .iter()
        .find(|p| p.metadata.name.as_deref() == Some("bastion-ssh-home-alice"))
        .unwrap();
    let spec = alice_pvc.spec.as_ref().unwrap();
    assert_eq!(
        spec.access_modes.as_deref(),
        Some(&["ReadWriteOnce".to_string()][..])
    );
    let storage = spec.resources.as_ref().unwrap().requests.as_ref().unwrap()["storage"]
        .0
        .as_str();
    assert_eq!(storage, "10Mi");
}

#[test]
fn test_pvc_ssh_bastion_non_shell_mode_no_home_pvcs() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion".into()),
            namespace: Some("infra".into()),
            uid: Some("uid-ssh-pvc2".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![SshUser {
                    name: "alice".into(),
                    uid: 1001,
                    gid: 1001,
                    mode: SshMode::Sftp,
                    restricted_rsync: None,
                    shell: None,
                    public_keys: String::new(),
                }],
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    };

    let pvcs = servarr_resources::pvc::build_all(&app, None)
        .unwrap()
        .claims;
    assert!(
        !pvcs.iter().any(|p| p
            .metadata
            .name
            .as_deref()
            .unwrap_or("")
            .contains("ssh-home")),
        "Non-shell modes must not create ssh-home PVCs"
    );
}

#[test]
fn test_deployment_ssh_bastion_shell_mode_home_mounts() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion".into()),
            namespace: Some("infra".into()),
            uid: Some("uid-ssh-shell".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![SshUser {
                    name: "alice".into(),
                    uid: 1001,
                    gid: 1001,
                    mode: SshMode::Shell,
                    restricted_rsync: None,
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
    let container = &pod_spec.containers[0];
    let mounts = container.volume_mounts.as_ref().unwrap();
    let volumes = pod_spec.volumes.as_ref().unwrap();

    assert!(
        mounts
            .iter()
            .any(|m| m.name == "ssh-home-alice" && m.mount_path == "/home/alice/.ssh"),
        "Shell mode must mount ssh-home-alice at /home/alice/.ssh"
    );
    assert!(
        volumes.iter().any(|v| v.name == "ssh-home-alice"),
        "Shell mode must have ssh-home-alice volume"
    );

    let init = pod_spec.init_containers.as_ref().unwrap();
    assert!(
        init.iter().any(|c| c.name == "setup-ssh-home"),
        "Shell mode must have setup-ssh-home init container"
    );
    let setup = init.iter().find(|c| c.name == "setup-ssh-home").unwrap();
    let setup_mounts = setup.volume_mounts.as_ref().unwrap();
    assert!(
        setup_mounts.iter().any(|m| m.name == "ssh-home-alice"),
        "setup-ssh-home must mount ssh-home-alice"
    );
}

#[test]
fn test_networkpolicy_builder() {
    let app = make_app(AppType::Sonarr);
    let np = servarr_resources::networkpolicy::build(&app, None).unwrap();

    assert_eq!(np.metadata.name.as_deref(), Some("test-app"));
    let spec = np.spec.unwrap();
    let ingress = spec.ingress.unwrap();
    assert_eq!(ingress.len(), 1);
    let ports = ingress[0].ports.as_ref().unwrap();
    assert_eq!(ports.len(), 1);
}

#[test]
fn test_configmap_builder_non_transmission() {
    let app = make_app(AppType::Sonarr);
    let cm = servarr_resources::configmap::build(&app);
    assert!(cm.is_none());
}

#[test]
fn test_httproute_builder_disabled() {
    let app = make_app(AppType::Sonarr);
    let route = servarr_resources::httproute::build(&app).unwrap();
    assert!(route.is_none());
}

#[test]
fn test_httproute_builder_enabled() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("test-uid-789".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            gateway: Some(GatewaySpec {
                enabled: Some(true),
                route_type: Some(RouteType::Http),
                parent_refs: vec![GatewayParentRef {
                    name: "istio-gateway".into(),
                    namespace: "istio-system".into(),
                    section_name: String::new(),
                }],
                hosts: vec!["sonarr.example.com".into()],
                tls: None,
            }),
            ..Default::default()
        },
        status: None,
    };

    let route = servarr_resources::httproute::build(&app).unwrap();
    assert!(route.is_some());
}

#[test]
fn test_custom_env_override() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("test-uid-abc".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            env: vec![
                servarr_crds::EnvVar {
                    name: "TZ".into(),
                    value: "America/Chicago".into(),
                },
                servarr_crds::EnvVar {
                    name: "CUSTOM_VAR".into(),
                    value: "custom_value".into(),
                },
            ],
            ..Default::default()
        },
        status: None,
    };

    let deploy = build_deployment(&app);
    let container = &deploy.spec.unwrap().template.spec.unwrap().containers[0];
    let env = container.env.as_ref().unwrap();

    // TZ should be overridden
    let tz = env.iter().find(|e| e.name == "TZ").unwrap();
    assert_eq!(tz.value.as_deref(), Some("America/Chicago"));

    // Custom var should be present
    assert!(env.iter().any(|e| e.name == "CUSTOM_VAR"));

    // Should not have duplicate TZ
    let tz_count = env.iter().filter(|e| e.name == "TZ").count();
    assert_eq!(tz_count, 1);
}

#[test]
fn test_custom_image_override() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("test-uid-def".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            image: Some(ImageSpec {
                repository: "my-registry/sonarr".into(),
                tag: "custom".into(),
                digest: String::new(),
                pull_policy: "Always".into(),
            }),
            ..Default::default()
        },
        status: None,
    };

    let deploy = build_deployment(&app);
    let container = &deploy.spec.unwrap().template.spec.unwrap().containers[0];
    assert_eq!(
        container.image.as_deref(),
        Some("my-registry/sonarr:custom")
    );
    assert_eq!(container.image_pull_policy.as_deref(), Some("Always"));
}

// #38: a CR pinning only `tag` inherits the app's default repository instead
// of producing a broken `:tag` reference with an empty repo.
#[test]
fn test_image_tag_only_inherits_default_repository() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("test-uid-tag-only".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            image: Some(ImageSpec {
                tag: "develop".into(),
                ..Default::default()
            }),
            ..Default::default()
        },
        status: None,
    };

    let deploy = build_deployment(&app);
    let container = &deploy.spec.unwrap().template.spec.unwrap().containers[0];
    assert_eq!(
        container.image.as_deref(),
        Some("linuxserver/sonarr:develop")
    );
}

// #38: a CR pinning only `repository` inherits the app's default tag.
#[test]
fn test_image_repository_only_inherits_default_tag() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("test-uid-repo-only".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            image: Some(ImageSpec {
                repository: "mirror/sonarr".into(),
                ..Default::default()
            }),
            ..Default::default()
        },
        status: None,
    };

    let deploy = build_deployment(&app);
    let container = &deploy.spec.unwrap().template.spec.unwrap().containers[0];
    let sonarr_tag = AppDefaults::try_for_app(&AppType::Sonarr)
        .expect("sonarr defaults")
        .image
        .tag;
    assert_eq!(
        container.image.as_deref(),
        Some(format!("mirror/sonarr:{sonarr_tag}").as_str())
    );
}

#[test]
fn test_image_digest_override() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("test-uid-ghi".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            image: Some(ImageSpec {
                repository: "linuxserver/sonarr".into(),
                tag: "ignored".into(),
                digest: "sha256:abc123".into(),
                pull_policy: "IfNotPresent".into(),
            }),
            ..Default::default()
        },
        status: None,
    };

    let deploy = build_deployment(&app);
    let container = &deploy.spec.unwrap().template.spec.unwrap().containers[0];
    assert_eq!(
        container.image.as_deref(),
        Some("linuxserver/sonarr@sha256:abc123")
    );
}

#[test]
fn test_nfs_mounts() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("test-uid-jkl".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            persistence: Some(PersistenceSpec {
                volumes: vec![PvcVolume {
                    name: "config".into(),
                    mount_path: "/config".into(),
                    access_mode: "ReadWriteOnce".into(),
                    size: "1Gi".into(),
                    storage_class: String::new(),
                    existing_claim_name: None,
                    allow_cluster_default: false,
                }],
                nfs_mounts: vec![NfsMount {
                    name: "media".into(),
                    server: "192.168.1.100".into(),
                    path: "/exports/media".into(),
                    mount_path: "/media".into(),
                    read_only: true,
                }],
                ..Default::default()
            }),
            ..Default::default()
        },
        status: None,
    };

    let deploy = build_deployment(&app);
    let pod_spec = deploy.spec.unwrap().template.spec.unwrap();
    let container = &pod_spec.containers[0];

    let mounts = container.volume_mounts.as_ref().unwrap();
    let nfs_mount = mounts.iter().find(|m| m.name == "nfs-media").unwrap();
    assert_eq!(nfs_mount.mount_path, "/media");
    assert_eq!(nfs_mount.read_only, Some(true));

    let volumes = pod_spec.volumes.as_ref().unwrap();
    let nfs_vol = volumes.iter().find(|v| v.name == "nfs-media").unwrap();
    let nfs = nfs_vol.nfs.as_ref().unwrap();
    assert_eq!(nfs.server, "192.168.1.100");
    assert_eq!(nfs.path, "/exports/media");
}

#[test]
fn test_image_override_from_env() {
    let app = make_app(AppType::Sonarr);

    let mut overrides = std::collections::HashMap::new();
    overrides.insert(
        "sonarr".to_string(),
        ImageSpec {
            repository: "custom-registry/sonarr".into(),
            tag: "99.0.0".into(),
            digest: String::new(),
            pull_policy: "IfNotPresent".into(),
        },
    );

    let deploy = servarr_resources::deployment::build(&app, &overrides).unwrap();
    let container = &deploy.spec.unwrap().template.spec.unwrap().containers[0];
    assert_eq!(
        container.image.as_deref(),
        Some("custom-registry/sonarr:99.0.0")
    );
}

#[test]
fn test_deployment_builder_plex() {
    let app = make_app(AppType::Plex);
    let deploy = build_deployment(&app);

    let spec = deploy.spec.unwrap();
    let pod_spec = spec.template.spec.unwrap();
    let container = &pod_spec.containers[0];

    assert_eq!(container.name, "plex");
    let plex_defaults = AppDefaults::try_for_app(&AppType::Plex).expect("plex defaults");
    let expected_plex_image = format!(
        "{}:{}",
        plex_defaults.image.repository, plex_defaults.image.tag
    );
    assert_eq!(
        container.image.as_deref(),
        Some(expected_plex_image.as_str())
    );

    // Check port
    let ports = container.ports.as_ref().unwrap();
    assert_eq!(ports.len(), 1);
    assert_eq!(ports[0].container_port, 32400);

    // LinuxServer security: PUID/PGID env vars
    let env = container.env.as_ref().unwrap();
    assert!(env.iter().any(|e| e.name == "PUID"));
    assert!(env.iter().any(|e| e.name == "PGID"));

    // Config-only: single volume mount
    let mounts = container.volume_mounts.as_ref().unwrap();
    assert!(
        mounts
            .iter()
            .any(|m| m.name == "config" && m.mount_path == "/config")
    );
    assert!(
        !mounts.iter().any(|m| m.name == "downloads"),
        "Plex should not have a downloads volume"
    );

    // LinuxServer security context
    let sec = container.security_context.as_ref().unwrap();
    assert_eq!(sec.run_as_non_root, Some(false));
    assert_eq!(sec.allow_privilege_escalation, Some(false));
}

#[test]
fn test_deployment_builder_jellyfin() {
    let app = make_app(AppType::Jellyfin);
    let deploy = build_deployment(&app);

    let spec = deploy.spec.unwrap();
    let pod_spec = spec.template.spec.unwrap();
    let container = &pod_spec.containers[0];

    assert_eq!(container.name, "jellyfin");
    let jf_defaults = AppDefaults::try_for_app(&AppType::Jellyfin).expect("jellyfin defaults");
    let expected_jf_image = format!("{}:{}", jf_defaults.image.repository, jf_defaults.image.tag);
    assert_eq!(container.image.as_deref(), Some(expected_jf_image.as_str()));

    // Check port
    let ports = container.ports.as_ref().unwrap();
    assert_eq!(ports.len(), 1);
    assert_eq!(ports[0].container_port, 8096);

    // LinuxServer security: PUID/PGID env vars
    let env = container.env.as_ref().unwrap();
    assert!(env.iter().any(|e| e.name == "PUID"));
    assert!(env.iter().any(|e| e.name == "PGID"));

    // Config-only: single volume mount
    let mounts = container.volume_mounts.as_ref().unwrap();
    assert!(
        mounts
            .iter()
            .any(|m| m.name == "config" && m.mount_path == "/config")
    );
    assert!(
        !mounts.iter().any(|m| m.name == "downloads"),
        "Jellyfin should not have a downloads volume"
    );
}

#[test]
fn test_cr_image_overrides_env_override() {
    // CR-level image spec should take priority over env overrides
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("test-uid-priority".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            image: Some(ImageSpec {
                repository: "cr-level/sonarr".into(),
                tag: "cr-tag".into(),
                digest: String::new(),
                pull_policy: "Always".into(),
            }),
            ..Default::default()
        },
        status: None,
    };

    let mut overrides = std::collections::HashMap::new();
    overrides.insert(
        "sonarr".to_string(),
        ImageSpec {
            repository: "env-level/sonarr".into(),
            tag: "env-tag".into(),
            digest: String::new(),
            pull_policy: "IfNotPresent".into(),
        },
    );

    let deploy = servarr_resources::deployment::build(&app, &overrides).unwrap();
    let container = &deploy.spec.unwrap().template.spec.unwrap().containers[0];
    // CR-level should win
    assert_eq!(container.image.as_deref(), Some("cr-level/sonarr:cr-tag"));
}

// ---------------------------------------------------------------------------
// secret::build_authorized_keys tests
// ---------------------------------------------------------------------------

#[test]
fn test_secret_non_ssh_app_returns_none() {
    let app = make_app(AppType::Sonarr);
    let secret = servarr_resources::secret::build_authorized_keys(&app);
    assert!(secret.is_none());
}

#[test]
fn test_secret_ssh_app_no_app_config_returns_none() {
    let app = make_app(AppType::SshBastion);
    let secret = servarr_resources::secret::build_authorized_keys(&app);
    assert!(secret.is_none());
}

#[test]
fn test_secret_ssh_app_empty_users_returns_none() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion".into()),
            namespace: Some("media".into()),
            uid: Some("uid-secret-1".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![],
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    };
    let secret = servarr_resources::secret::build_authorized_keys(&app);
    assert!(secret.is_none());
}

#[test]
fn test_secret_ssh_app_users_with_empty_keys_returns_none() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion".into()),
            namespace: Some("media".into()),
            uid: Some("uid-secret-2".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![SshUser {
                    name: "alice".into(),
                    uid: 1000,
                    gid: 1000,
                    mode: SshMode::Shell,
                    restricted_rsync: None,
                    shell: None,
                    public_keys: String::new(),
                }],
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    };
    let secret = servarr_resources::secret::build_authorized_keys(&app);
    assert!(secret.is_none());
}

#[test]
fn test_secret_ssh_app_valid_users_returns_secret() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion".into()),
            namespace: Some("media".into()),
            uid: Some("uid-secret-3".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![
                    SshUser {
                        name: "alice".into(),
                        uid: 1000,
                        gid: 1000,
                        mode: SshMode::Shell,
                        restricted_rsync: None,
                        shell: None,
                        public_keys: "ssh-ed25519 AAAA alice@host".into(),
                    },
                    SshUser {
                        name: "bob".into(),
                        uid: 1001,
                        gid: 1001,
                        mode: SshMode::Shell,
                        restricted_rsync: None,
                        shell: None,
                        public_keys: "ssh-rsa BBBB bob@host".into(),
                    },
                ],
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    };
    let secret = servarr_resources::secret::build_authorized_keys(&app);
    assert!(secret.is_some());

    let secret = secret.unwrap();
    assert_eq!(
        secret.metadata.name.as_deref(),
        Some("bastion-authorized-keys")
    );
    assert_eq!(secret.metadata.namespace.as_deref(), Some("media"));
    assert_eq!(secret.type_.as_deref(), Some("Opaque"));

    let string_data = secret.string_data.unwrap();
    assert_eq!(string_data.len(), 2);
    assert_eq!(string_data["alice"], "ssh-ed25519 AAAA alice@host");
    assert_eq!(string_data["bob"], "ssh-rsa BBBB bob@host");

    // Owner references should be set
    let owner_refs = secret.metadata.owner_references.unwrap();
    assert_eq!(owner_refs.len(), 1);
    assert_eq!(owner_refs[0].uid, "uid-secret-3");
}

// ---------------------------------------------------------------------------
// certificate::build tests
// ---------------------------------------------------------------------------

#[test]
fn test_certificate_no_gateway_returns_none() {
    let app = make_app(AppType::Sonarr);
    let cert = servarr_resources::certificate::build(&app).unwrap();
    assert!(cert.is_none());
}

#[test]
fn test_certificate_gateway_disabled_returns_none() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("uid-cert-1".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            gateway: Some(GatewaySpec {
                enabled: Some(false),
                ..Default::default()
            }),
            ..Default::default()
        },
        status: None,
    };
    let cert = servarr_resources::certificate::build(&app).unwrap();
    assert!(cert.is_none());
}

#[test]
fn test_certificate_gateway_enabled_no_tls_returns_none() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("uid-cert-2".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            gateway: Some(GatewaySpec {
                enabled: Some(true),
                tls: None,
                ..Default::default()
            }),
            ..Default::default()
        },
        status: None,
    };
    let cert = servarr_resources::certificate::build(&app).unwrap();
    assert!(cert.is_none());
}

#[test]
fn test_certificate_tls_disabled_returns_none() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("uid-cert-3".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            gateway: Some(GatewaySpec {
                enabled: Some(true),
                tls: Some(TlsSpec {
                    enabled: false,
                    cert_issuer: "letsencrypt".into(),
                    secret_name: None,
                }),
                ..Default::default()
            }),
            ..Default::default()
        },
        status: None,
    };
    let cert = servarr_resources::certificate::build(&app).unwrap();
    assert!(cert.is_none());
}

#[test]
fn test_certificate_tls_enabled_empty_issuer_returns_none() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("uid-cert-4".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            gateway: Some(GatewaySpec {
                enabled: Some(true),
                tls: Some(TlsSpec {
                    enabled: true,
                    cert_issuer: String::new(),
                    secret_name: None,
                }),
                ..Default::default()
            }),
            ..Default::default()
        },
        status: None,
    };
    let cert = servarr_resources::certificate::build(&app).unwrap();
    assert!(cert.is_none());
}

#[test]
fn test_certificate_tls_enabled_valid_issuer_returns_certificate() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("uid-cert-5".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            gateway: Some(GatewaySpec {
                enabled: Some(true),
                hosts: vec!["sonarr.example.com".into(), "sonarr.local".into()],
                tls: Some(TlsSpec {
                    enabled: true,
                    cert_issuer: "letsencrypt-prod".into(),
                    secret_name: None,
                }),
                ..Default::default()
            }),
            ..Default::default()
        },
        status: None,
    };
    let cert = servarr_resources::certificate::build(&app).unwrap();
    assert!(cert.is_some());

    let cert = cert.unwrap();
    assert_eq!(cert.metadata.name.as_deref(), Some("test-app"));
    assert_eq!(cert.metadata.namespace.as_deref(), Some("media"));
    assert_eq!(cert.data["spec"]["secretName"], "test-app-tls");
    assert_eq!(cert.data["spec"]["issuerRef"]["name"], "letsencrypt-prod");
    assert_eq!(cert.data["spec"]["issuerRef"]["kind"], "ClusterIssuer");

    let dns_names = cert.data["spec"]["dnsNames"].as_array().unwrap();
    assert_eq!(dns_names.len(), 2);
    assert_eq!(dns_names[0], "sonarr.example.com");
    assert_eq!(dns_names[1], "sonarr.local");
}

#[test]
fn test_certificate_custom_secret_name() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("uid-cert-6".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            gateway: Some(GatewaySpec {
                enabled: Some(true),
                hosts: vec!["sonarr.example.com".into()],
                tls: Some(TlsSpec {
                    enabled: true,
                    cert_issuer: "letsencrypt-prod".into(),
                    secret_name: Some("my-custom-tls-secret".into()),
                }),
                ..Default::default()
            }),
            ..Default::default()
        },
        status: None,
    };
    let cert = servarr_resources::certificate::build(&app)
        .unwrap()
        .unwrap();
    assert_eq!(cert.metadata.name.as_deref(), Some("test-app"));
    assert_eq!(cert.data["spec"]["secretName"], "my-custom-tls-secret");
}

// ---------------------------------------------------------------------------
// tcproute::build tests
// ---------------------------------------------------------------------------

#[test]
fn test_tcproute_no_gateway_returns_none() {
    let app = make_app(AppType::Sonarr);
    let route = servarr_resources::tcproute::build(&app).unwrap();
    assert!(route.is_none());
}

#[test]
fn test_tcproute_gateway_disabled_returns_none() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("uid-tcp-1".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            gateway: Some(GatewaySpec {
                enabled: Some(false),
                ..Default::default()
            }),
            ..Default::default()
        },
        status: None,
    };
    let route = servarr_resources::tcproute::build(&app).unwrap();
    assert!(route.is_none());
}

#[test]
fn test_tcproute_http_route_no_tls_returns_none() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("uid-tcp-2".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            gateway: Some(GatewaySpec {
                enabled: Some(true),
                route_type: Some(RouteType::Http),
                parent_refs: vec![GatewayParentRef {
                    name: "gw".into(),
                    namespace: String::new(),
                    section_name: String::new(),
                }],
                hosts: vec!["sonarr.example.com".into()],
                tls: None,
            }),
            ..Default::default()
        },
        status: None,
    };
    let route = servarr_resources::tcproute::build(&app).unwrap();
    assert!(route.is_none());
}

#[test]
fn test_tcproute_tcp_route_type_returns_some() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("uid-tcp-3".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            gateway: Some(GatewaySpec {
                enabled: Some(true),
                route_type: Some(RouteType::Tcp),
                parent_refs: vec![GatewayParentRef {
                    name: "my-gateway".into(),
                    namespace: String::new(),
                    section_name: String::new(),
                }],
                hosts: vec![],
                tls: None,
            }),
            ..Default::default()
        },
        status: None,
    };
    let route = servarr_resources::tcproute::build(&app).unwrap();
    assert!(route.is_some());

    let route = route.unwrap();
    assert_eq!(route.metadata.name.as_deref(), Some("test-app"));
    assert_eq!(route.metadata.namespace.as_deref(), Some("media"));

    // Check parent refs
    let parent_refs = route.data["spec"]["parentRefs"].as_array().unwrap();
    assert_eq!(parent_refs.len(), 1);
    assert_eq!(parent_refs[0]["name"], "my-gateway");
    // namespace is empty, should not be present
    assert!(parent_refs[0].get("namespace").is_none());

    // Check backend refs use default sonarr port (8989)
    let rules = route.data["spec"]["rules"].as_array().unwrap();
    let backend_refs = rules[0]["backendRefs"].as_array().unwrap();
    assert_eq!(backend_refs[0]["name"], "test-app");
    assert_eq!(backend_refs[0]["port"], 8989);
}

#[test]
fn test_tcproute_http_route_with_tls_enabled_returns_some() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("uid-tcp-4".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            gateway: Some(GatewaySpec {
                enabled: Some(true),
                route_type: Some(RouteType::Http),
                parent_refs: vec![GatewayParentRef {
                    name: "gw".into(),
                    namespace: "istio-system".into(),
                    section_name: String::new(),
                }],
                hosts: vec!["sonarr.example.com".into()],
                tls: Some(TlsSpec {
                    enabled: true,
                    cert_issuer: "letsencrypt".into(),
                    secret_name: None,
                }),
            }),
            ..Default::default()
        },
        status: None,
    };
    // TLS enabled forces TCP mode even when route_type is Http
    let route = servarr_resources::tcproute::build(&app).unwrap();
    assert!(route.is_some());

    let route = route.unwrap();
    let parent_refs = route.data["spec"]["parentRefs"].as_array().unwrap();
    assert_eq!(parent_refs[0]["name"], "gw");
    assert_eq!(parent_refs[0]["namespace"], "istio-system");
}

#[test]
fn test_tcproute_parent_refs_with_namespace_and_section_name() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("uid-tcp-5".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            gateway: Some(GatewaySpec {
                enabled: Some(true),
                route_type: Some(RouteType::Tcp),
                parent_refs: vec![GatewayParentRef {
                    name: "my-gateway".into(),
                    namespace: "gateway-ns".into(),
                    section_name: "tcp-listener".into(),
                }],
                hosts: vec![],
                tls: None,
            }),
            ..Default::default()
        },
        status: None,
    };
    let route = servarr_resources::tcproute::build(&app).unwrap().unwrap();

    let parent_refs = route.data["spec"]["parentRefs"].as_array().unwrap();
    assert_eq!(parent_refs.len(), 1);
    assert_eq!(parent_refs[0]["name"], "my-gateway");
    assert_eq!(parent_refs[0]["namespace"], "gateway-ns");
    assert_eq!(parent_refs[0]["sectionName"], "tcp-listener");
}

// ============================================================
// ConfigMap coverage tests
// ============================================================

#[test]
fn test_configmap_sabnzbd_with_host_whitelist() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("sabnzbd".into()),
            namespace: Some("media".into()),
            uid: Some("uid-sab-wl".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sabnzbd,
            app_config: Some(AppConfig::Sabnzbd(SabnzbdConfig {
                host_whitelist: vec!["sabnzbd.example.com".into(), "sab.local".into()],
                tar_unpack: false,
            })),
            ..Default::default()
        },
        status: None,
    };

    let cm = servarr_resources::configmap::build(&app);
    assert!(
        cm.is_some(),
        "SABnzbd with host_whitelist should produce a ConfigMap"
    );
    let cm = cm.unwrap();
    let data = cm.data.unwrap();
    assert!(data.contains_key("apply-whitelist.sh"));
    assert!(data.contains_key("host-whitelist"));
    assert_eq!(data["host-whitelist"], "sabnzbd.example.com, sab.local");
}

#[test]
fn test_configmap_sabnzbd_empty_host_whitelist_returns_none() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("sabnzbd".into()),
            namespace: Some("media".into()),
            uid: Some("uid-sab-empty".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sabnzbd,
            app_config: Some(AppConfig::Sabnzbd(SabnzbdConfig {
                host_whitelist: vec![],
                tar_unpack: false,
            })),
            ..Default::default()
        },
        status: None,
    };

    let cm = servarr_resources::configmap::build(&app);
    assert!(
        cm.is_none(),
        "SABnzbd with empty host_whitelist should return None"
    );
}

#[test]
fn test_configmap_ssh_bastion_restricted_rsync() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion".into()),
            namespace: Some("infra".into()),
            uid: Some("uid-ssh-rr".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![SshUser {
                    name: "backup".into(),
                    uid: 1000,
                    gid: 1000,
                    mode: SshMode::RestrictedRsync,
                    restricted_rsync: Some(RestrictedRsyncConfig {
                        allowed_paths: vec!["/data/backups".into(), "/media".into()],
                    }),
                    shell: None,
                    public_keys: "ssh-ed25519 AAAA".into(),
                }],
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    };

    let cm = servarr_resources::configmap::build_ssh_bastion_restricted_rsync(&app);
    assert!(
        cm.is_some(),
        "SSH bastion in RestrictedRsync mode should produce a ConfigMap"
    );
    let cm = cm.unwrap();
    let data = cm.data.unwrap();
    assert!(data.contains_key("restricted-rsync-backup.sh"));
    let script = &data["restricted-rsync-backup.sh"];
    assert!(script.contains("/data/backups"));
    assert!(script.contains("/media"));
    assert!(
        script.contains("--sender"),
        "script must enforce read-only via --sender check"
    );
    assert!(
        !script.contains("READONLY"),
        "READONLY variable must not exist; read-only is always enforced"
    );
}

#[test]
fn test_configmap_ssh_bastion_rsync_mode_produces_configmap() {
    // SshMode::Rsync should also produce the read-only rsync wrapper, without path restrictions.
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion".into()),
            namespace: Some("infra".into()),
            uid: Some("uid-ssh-rsync".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![SshUser {
                    name: "backup".into(),
                    uid: 1000,
                    gid: 1000,
                    mode: SshMode::Rsync,
                    restricted_rsync: None,
                    shell: None,
                    public_keys: "ssh-ed25519 AAAA".into(),
                }],
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    };

    let cm = servarr_resources::configmap::build_ssh_bastion_restricted_rsync(&app);
    assert!(
        cm.is_some(),
        "SshMode::Rsync should produce a restricted-rsync ConfigMap"
    );
    let script = &cm.unwrap().data.unwrap()["restricted-rsync-backup.sh"];
    assert!(
        script.contains("--sender"),
        "script must enforce read-only via --sender check"
    );
    // No allowed paths configured — ALLOWED_PATHS array must be empty
    assert!(
        script.contains("ALLOWED_PATHS=(\n\n)") || script.contains("ALLOWED_PATHS=(\n)"),
        "Rsync mode must have empty ALLOWED_PATHS"
    );
}

#[test]
fn test_configmap_ssh_bastion_restricted_rsync_non_ssh_returns_none() {
    let app = make_app(AppType::Sonarr);
    let cm = servarr_resources::configmap::build_ssh_bastion_restricted_rsync(&app);
    assert!(
        cm.is_none(),
        "Non-SSH app should return None for restricted-rsync ConfigMap"
    );
}

#[test]
fn test_configmap_ssh_bastion_interactive_mode_returns_none() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion".into()),
            namespace: Some("infra".into()),
            uid: Some("uid-ssh-int".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![],
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    };

    let cm = servarr_resources::configmap::build_ssh_bastion_restricted_rsync(&app);
    assert!(
        cm.is_none(),
        "SSH bastion with no rsync-mode users should return None for restricted-rsync"
    );
}

#[test]
fn test_configmap_prowlarr_definitions() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("prowlarr".into()),
            namespace: Some("media".into()),
            uid: Some("uid-prowl-def".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Prowlarr,
            app_config: Some(AppConfig::Prowlarr(ProwlarrConfig {
                custom_definitions: vec![
                    IndexerDefinition {
                        name: "my-tracker".into(),
                        content: "id: my-tracker\nname: My Tracker".into(),
                    },
                    IndexerDefinition {
                        name: "another-tracker".into(),
                        content: "id: another\nname: Another".into(),
                    },
                ],
            })),
            ..Default::default()
        },
        status: None,
    };

    let cm = servarr_resources::configmap::build_prowlarr_definitions(&app);
    assert!(
        cm.is_some(),
        "Prowlarr with custom_definitions should produce a ConfigMap"
    );
    let cm = cm.unwrap();
    let data = cm.data.unwrap();
    assert!(data.contains_key("my-tracker.yml"));
    assert!(data.contains_key("another-tracker.yml"));
    assert_eq!(data["my-tracker.yml"], "id: my-tracker\nname: My Tracker");
}

#[test]
fn test_configmap_prowlarr_empty_definitions_returns_none() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("prowlarr".into()),
            namespace: Some("media".into()),
            uid: Some("uid-prowl-empty".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Prowlarr,
            app_config: Some(AppConfig::Prowlarr(ProwlarrConfig {
                custom_definitions: vec![],
            })),
            ..Default::default()
        },
        status: None,
    };

    let cm = servarr_resources::configmap::build_prowlarr_definitions(&app);
    assert!(
        cm.is_none(),
        "Prowlarr with empty custom_definitions should return None"
    );
}

#[test]
fn test_configmap_tar_unpack_enabled() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("sabnzbd".into()),
            namespace: Some("media".into()),
            uid: Some("uid-sab-tar".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sabnzbd,
            app_config: Some(AppConfig::Sabnzbd(SabnzbdConfig {
                host_whitelist: vec![],
                tar_unpack: true,
            })),
            ..Default::default()
        },
        status: None,
    };

    let cm = servarr_resources::configmap::build_tar_unpack(&app);
    assert!(
        cm.is_some(),
        "SABnzbd with tar_unpack=true should produce a ConfigMap"
    );
    let cm = cm.unwrap();
    let data = cm.data.unwrap();
    assert!(data.contains_key("install-tar-tools.sh"));
    assert!(data.contains_key("unpack-tar.sh"));
    assert!(data["install-tar-tools.sh"].contains("apk add"));
    assert!(data["unpack-tar.sh"].contains("tar"));
}

#[test]
fn test_configmap_tar_unpack_disabled_returns_none() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("sabnzbd".into()),
            namespace: Some("media".into()),
            uid: Some("uid-sab-notar".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sabnzbd,
            app_config: Some(AppConfig::Sabnzbd(SabnzbdConfig {
                host_whitelist: vec![],
                tar_unpack: false,
            })),
            ..Default::default()
        },
        status: None,
    };

    let cm = servarr_resources::configmap::build_tar_unpack(&app);
    assert!(
        cm.is_none(),
        "SABnzbd with tar_unpack=false should return None"
    );
}

// ============================================================
// Deployment coverage tests
// ============================================================

/// Regression test for #535: Seerr's fixed uid/gid 1000 (unlike the LinuxServer images
/// it may replace via an Overseerr->Seerr migration, which self-chown via PUID/PGID) can't
/// write to a config volume still owned by the old app's uid/gid. An init container must
/// conditionally chown /app/config to 1000:1000 when the current owner doesn't match --
/// running as root, since the migration itself requires elevated permission regardless of
/// the current owner.
#[test]
fn test_deployment_seerr_config_ownership_migration_init_container() {
    let mut app = make_app(AppType::Seerr);
    migrating_seerr(&mut app);
    let deploy =
        servarr_resources::deployment::build(&app, &std::collections::HashMap::new()).unwrap();
    let pod_spec = deploy.spec.unwrap().template.spec.unwrap();

    let init = pod_spec
        .init_containers
        .as_ref()
        .expect("Seerr deployment must have init containers");
    let migrate = init
        .iter()
        .find(|c| c.name == "migrate-config-ownership")
        .expect("migrate-config-ownership init container must be present");

    let init_sec = migrate
        .security_context
        .as_ref()
        .expect("chown init container needs a security context");
    assert_eq!(
        init_sec.run_as_user,
        Some(0),
        "must run as root to chown regardless of the volume's current owner"
    );
    let caps = init_sec
        .capabilities
        .as_ref()
        .expect("chown init container must not silently inherit an all-capabilities root");
    assert_eq!(
        caps.drop.as_deref(),
        Some(["ALL".to_string()].as_slice()),
        "must drop all capabilities by default, matching the pod's hardened baseline"
    );
    assert_eq!(
        caps.add.as_deref(),
        Some(
            [
                "CHOWN".to_string(),
                "FOWNER".to_string(),
                "SETGID".to_string(),
                "SETUID".to_string(),
            ]
            .as_slice()
        ),
        "must match the same capability set the LinuxServer profile uses"
    );

    let mounts = migrate
        .volume_mounts
        .as_ref()
        .expect("chown init container must mount the config volume");
    assert!(
        mounts
            .iter()
            .any(|m| m.name == "config" && m.mount_path == "/app/config"),
        "must mount the config volume at /app/config to match Seerr's own mount path"
    );

    let command = migrate.command.as_ref().expect("must have a command");
    let script = command.join(" ");
    assert!(
        script.contains("1000"),
        "script must reference the target uid/gid 1000: {script}"
    );
    assert!(
        script.contains("/app/config"),
        "script must operate on /app/config: {script}"
    );
}

fn has_migrate_config_ownership_container(app: &ServarrApp) -> bool {
    let deploy =
        servarr_resources::deployment::build(app, &std::collections::HashMap::new()).unwrap();
    deploy
        .spec
        .unwrap()
        .template
        .spec
        .unwrap()
        .init_containers
        .unwrap_or_default()
        .iter()
        .any(|c| c.name == "migrate-config-ownership")
}

/// Regression test for the confused-deputy / uid-mismatch findings on #535's review: the
/// chown init container must never run when the caller has overridden uid/gid/security or
/// pointed the config volume at a claim the operator didn't provision -- otherwise the
/// chown target can silently diverge from what the app actually runs as, or a caller with
/// only `create servarrapps` RBAC could weaponize it to rewrite ownership on an arbitrary
/// same-namespace PVC.
#[test]
fn test_deployment_seerr_config_ownership_migration_skipped_when_uid_overridden() {
    let mut app = make_app(AppType::Seerr);
    migrating_seerr(&mut app);
    app.spec.uid = Some(1001);
    assert!(
        !has_migrate_config_ownership_container(&app),
        "must skip the chown container when spec.uid is explicitly set -- otherwise it \
         could chown to a uid the app doesn't actually run as"
    );
}

#[test]
fn test_deployment_seerr_config_ownership_migration_skipped_when_security_overridden() {
    let mut app = make_app(AppType::Seerr);
    migrating_seerr(&mut app);
    app.spec.security = Some(SecurityProfile {
        profile_type: SecurityProfileType::NonRoot,
        user: 2000,
        group: 2000,
        ..Default::default()
    });
    assert!(
        !has_migrate_config_ownership_container(&app),
        "must skip the chown container when spec.security is explicitly set -- otherwise \
         it could chown to a uid the app doesn't actually run as"
    );
}

#[test]
fn test_deployment_seerr_config_ownership_migration_skipped_for_existing_claim_name() {
    let mut app = make_app(AppType::Seerr);
    migrating_seerr(&mut app);
    app.spec.persistence = Some(PersistenceSpec {
        volumes: vec![PvcVolume {
            name: "config".into(),
            mount_path: "/app/config".into(),
            existing_claim_name: Some("some-other-workloads-pvc".into()),
            allow_cluster_default: false,
            access_mode: "ReadWriteOnce".into(),
            storage_class: String::new(),
            size: String::new(),
        }],
        nfs_mounts: vec![],
        removed_default_volumes: vec![],
    });
    assert!(
        !has_migrate_config_ownership_container(&app),
        "must skip the chown container when the config volume is a user-supplied claim -- \
         the operator must never chown storage it didn't provision"
    );
}

#[test]
fn test_deployment_non_seerr_app_has_no_config_ownership_migration_container() {
    let app = make_app(AppType::Sonarr);
    assert!(
        !has_migrate_config_ownership_container(&app),
        "only Seerr apps should ever get the migrate-config-ownership init container"
    );
}

#[test]
fn test_deployment_sabnzbd_host_whitelist_init_container() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("sabnzbd".into()),
            namespace: Some("media".into()),
            uid: Some("uid-sab-wl-deploy".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sabnzbd,
            app_config: Some(AppConfig::Sabnzbd(SabnzbdConfig {
                host_whitelist: vec!["sabnzbd.example.com".into()],
                tar_unpack: false,
            })),
            ..Default::default()
        },
        status: None,
    };

    let deploy = build_deployment(&app);
    let pod_spec = deploy.spec.unwrap().template.spec.unwrap();

    let init = pod_spec.init_containers.as_ref().unwrap();
    assert!(
        init.iter().any(|c| c.name == "apply-whitelist"),
        "SABnzbd with host_whitelist should have apply-whitelist init container"
    );

    // Verify the whitelist CSV is passed as an argument
    let whitelist_init = init.iter().find(|c| c.name == "apply-whitelist").unwrap();
    let cmd = whitelist_init.command.as_ref().unwrap();
    assert!(
        cmd.iter().any(|arg| arg.contains("sabnzbd.example.com")),
        "Init container command should contain the whitelist CSV"
    );
}

#[test]
fn test_deployment_sabnzbd_tar_unpack_init_containers() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("sabnzbd".into()),
            namespace: Some("media".into()),
            uid: Some("uid-sab-tar-deploy".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sabnzbd,
            app_config: Some(AppConfig::Sabnzbd(SabnzbdConfig {
                host_whitelist: vec![],
                tar_unpack: true,
            })),
            ..Default::default()
        },
        status: None,
    };

    let deploy = build_deployment(&app);
    let pod_spec = deploy.spec.unwrap().template.spec.unwrap();

    let init = pod_spec.init_containers.as_ref().unwrap();
    assert!(
        init.iter().any(|c| c.name == "install-tar-tools"),
        "SABnzbd with tar_unpack should have install-tar-tools init container"
    );

    // Check that tar-unpack-scripts volume exists
    let volumes = pod_spec.volumes.as_ref().unwrap();
    assert!(
        volumes.iter().any(|v| v.name == "tar-unpack-scripts"),
        "Should have tar-unpack-scripts volume"
    );
}

#[test]
fn test_deployment_prowlarr_definitions_volume() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("prowlarr".into()),
            namespace: Some("media".into()),
            uid: Some("uid-prowl-deploy".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Prowlarr,
            app_config: Some(AppConfig::Prowlarr(ProwlarrConfig {
                custom_definitions: vec![IndexerDefinition {
                    name: "my-tracker".into(),
                    content: "id: my-tracker".into(),
                }],
            })),
            ..Default::default()
        },
        status: None,
    };

    let deploy = build_deployment(&app);
    let pod_spec = deploy.spec.unwrap().template.spec.unwrap();
    let container = &pod_spec.containers[0];

    // Should have prowlarr-definitions volume mount
    let mounts = container.volume_mounts.as_ref().unwrap();
    assert!(
        mounts.iter().any(|m| m.name == "prowlarr-definitions"
            && m.mount_path == "/config/Definitions/Custom"
            && m.read_only == Some(true)),
        "Prowlarr with custom_definitions should have definitions volume mount"
    );

    // Should have prowlarr-definitions volume
    let volumes = pod_spec.volumes.as_ref().unwrap();
    assert!(
        volumes.iter().any(|v| v.name == "prowlarr-definitions"),
        "Should have prowlarr-definitions volume"
    );
}

#[test]
fn test_deployment_custom_resources() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("uid-res".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            resources: Some(ResourceRequirements {
                limits: ResourceList {
                    cpu: "2".into(),
                    memory: "1Gi".into(),
                },
                requests: ResourceList {
                    cpu: "500m".into(),
                    memory: "256Mi".into(),
                },
            }),
            ..Default::default()
        },
        status: None,
    };

    let deploy = build_deployment(&app);
    let container = &deploy.spec.unwrap().template.spec.unwrap().containers[0];
    let resources = container.resources.as_ref().unwrap();

    let limits = resources.limits.as_ref().unwrap();
    assert_eq!(limits["cpu"].0, "2");
    assert_eq!(limits["memory"].0, "1Gi");

    let requests = resources.requests.as_ref().unwrap();
    assert_eq!(requests["cpu"].0, "500m");
    assert_eq!(requests["memory"].0, "256Mi");
}

#[test]
fn test_deployment_custom_probes() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("uid-probes".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            probes: Some(ProbeSpec {
                liveness: ProbeConfig {
                    probe_type: ProbeType::Tcp,
                    initial_delay_seconds: 60,
                    period_seconds: 20,
                    timeout_seconds: 5,
                    failure_threshold: 5,
                    ..Default::default()
                },
                readiness: ProbeConfig {
                    probe_type: ProbeType::Tcp,
                    initial_delay_seconds: 15,
                    period_seconds: 5,
                    timeout_seconds: 2,
                    failure_threshold: 3,
                    ..Default::default()
                },
            }),
            ..Default::default()
        },
        status: None,
    };

    let deploy = build_deployment(&app);
    let container = &deploy.spec.unwrap().template.spec.unwrap().containers[0];

    let liveness = container.liveness_probe.as_ref().unwrap();
    assert!(
        liveness.tcp_socket.is_some(),
        "Liveness should be TCP probe"
    );
    assert_eq!(liveness.initial_delay_seconds, Some(60));
    assert_eq!(liveness.period_seconds, Some(20));

    let readiness = container.readiness_probe.as_ref().unwrap();
    assert!(
        readiness.tcp_socket.is_some(),
        "Readiness should be TCP probe"
    );
    assert_eq!(readiness.initial_delay_seconds, Some(15));
}

#[test]
fn test_deployment_gpu_resources() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("jellyfin".into()),
            namespace: Some("media".into()),
            uid: Some("uid-gpu".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Jellyfin,
            gpu: Some(GpuSpec {
                nvidia: Some(1),
                intel: Some(1),
                amd: None,
            }),
            ..Default::default()
        },
        status: None,
    };

    let deploy = build_deployment(&app);
    let container = &deploy.spec.unwrap().template.spec.unwrap().containers[0];
    let resources = container.resources.as_ref().unwrap();

    let limits = resources.limits.as_ref().unwrap();
    assert_eq!(limits["nvidia.com/gpu"].0, "1");
    assert_eq!(limits["gpu.intel.com/i915"].0, "1");
    assert!(
        !limits.contains_key("amd.com/gpu"),
        "AMD GPU should not be present when None"
    );

    let requests = resources.requests.as_ref().unwrap();
    assert_eq!(requests["nvidia.com/gpu"].0, "1");
    assert_eq!(requests["gpu.intel.com/i915"].0, "1");
}

// ============================================================
// NetworkPolicy coverage tests
// ============================================================

#[test]
fn test_networkpolicy_gateway_namespace_ingress() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("sonarr".into()),
            namespace: Some("media".into()),
            uid: Some("uid-np-gw".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            gateway: Some(GatewaySpec {
                enabled: Some(true),
                route_type: Some(RouteType::Http),
                parent_refs: vec![GatewayParentRef {
                    name: "my-gateway".into(),
                    namespace: "gateway-ns".into(),
                    section_name: String::new(),
                }],
                hosts: vec!["sonarr.example.com".into()],
                tls: None,
            }),
            ..Default::default()
        },
        status: None,
    };

    let np = servarr_resources::networkpolicy::build(&app, None).unwrap();
    let spec = np.spec.unwrap();
    let ingress = spec.ingress.unwrap();

    // Should have a rule allowing from gateway namespace
    let gw_rule = ingress.iter().find(|r| {
        r.from.as_ref().is_some_and(|peers| {
            peers.iter().any(|p| {
                p.namespace_selector.as_ref().is_some_and(|ns| {
                    ns.match_labels.as_ref().is_some_and(|labels| {
                        labels.get("kubernetes.io/metadata.name") == Some(&"gateway-ns".to_string())
                    })
                })
            })
        })
    });
    assert!(
        gw_rule.is_some(),
        "Should have ingress rule for gateway namespace"
    );
}

#[test]
fn test_networkpolicy_ssh_bastion_ingress() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion".into()),
            namespace: Some("infra".into()),
            uid: Some("uid-np-ssh".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![],
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    };

    let np = servarr_resources::networkpolicy::build(&app, None).unwrap();
    let spec = np.spec.unwrap();
    let ingress = spec.ingress.unwrap();

    // Should have a rule allowing from 0.0.0.0/0
    let ssh_rule = ingress.iter().find(|r| {
        r.from.as_ref().is_some_and(|peers| {
            peers
                .iter()
                .any(|p| p.ip_block.as_ref().is_some_and(|ip| ip.cidr == "0.0.0.0/0"))
        })
    });
    assert!(
        ssh_rule.is_some(),
        "SSH bastion should allow ingress from 0.0.0.0/0"
    );
}

#[test]
fn test_networkpolicy_transmission_peer_port() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("transmission".into()),
            namespace: Some("media".into()),
            uid: Some("uid-np-peer".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Transmission,
            app_config: Some(AppConfig::Transmission(TransmissionConfig {
                peer_port: Some(PeerPortConfig {
                    port: 51413,
                    host_port: false,
                    ..Default::default()
                }),
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    };

    let np = servarr_resources::networkpolicy::build(&app, None).unwrap();
    let spec = np.spec.unwrap();
    let ingress = spec.ingress.unwrap();

    // Should have a peer port rule with both TCP and UDP
    let peer_rule = ingress.iter().find(|r| {
        r.ports.as_ref().is_some_and(|ports| {
            ports.len() == 2
                && ports.iter().any(|p| p.protocol.as_deref() == Some("TCP"))
                && ports.iter().any(|p| p.protocol.as_deref() == Some("UDP"))
        })
    });
    assert!(
        peer_rule.is_some(),
        "Transmission with peer_port should have TCP+UDP ingress rule"
    );
}

#[test]
fn test_networkpolicy_internet_egress_default_denied_cidrs() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("sonarr".into()),
            namespace: Some("media".into()),
            uid: Some("uid-np-egress".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            network_policy_config: Some(NetworkPolicyConfig {
                allow_same_namespace: true,
                allow_dns: true,
                allow_internet_egress: true,
                denied_cidr_blocks: vec![],
                custom_egress_rules: vec![],
            }),
            ..Default::default()
        },
        status: None,
    };

    let np = servarr_resources::networkpolicy::build(&app, None).unwrap();
    let spec = np.spec.unwrap();
    let egress = spec.egress.unwrap();

    // Should have internet egress rule with default denied CIDRs
    let internet_rule = egress.iter().find(|r| {
        r.to.as_ref().is_some_and(|peers| {
            peers.iter().any(|p| {
                p.ip_block.as_ref().is_some_and(|ip| {
                    ip.cidr == "0.0.0.0/0"
                        && ip.except.as_ref().is_some_and(|e| {
                            e.contains(&"10.0.0.0/8".to_string())
                                && e.contains(&"172.16.0.0/12".to_string())
                                && e.contains(&"192.168.0.0/16".to_string())
                                && e.contains(&"169.254.0.0/16".to_string())
                        })
                })
            })
        })
    });
    assert!(
        internet_rule.is_some(),
        "Internet egress should use default denied CIDRs including link-local"
    );
}

#[test]
fn test_networkpolicy_internet_egress_custom_denied_cidrs() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("sonarr".into()),
            namespace: Some("media".into()),
            uid: Some("uid-np-custom-cidr".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            network_policy_config: Some(NetworkPolicyConfig {
                allow_same_namespace: true,
                allow_dns: true,
                allow_internet_egress: true,
                denied_cidr_blocks: vec!["10.0.0.0/8".into(), "192.168.0.0/16".into()],
                custom_egress_rules: vec![],
            }),
            ..Default::default()
        },
        status: None,
    };

    let np = servarr_resources::networkpolicy::build(&app, None).unwrap();
    let spec = np.spec.unwrap();
    let egress = spec.egress.unwrap();

    let internet_rule = egress.iter().find(|r| {
        r.to.as_ref().is_some_and(|peers| {
            peers.iter().any(|p| {
                p.ip_block.as_ref().is_some_and(|ip| {
                    ip.cidr == "0.0.0.0/0"
                        && ip.except.as_ref().is_some_and(|e| {
                            e.len() == 2
                                && e.contains(&"10.0.0.0/8".to_string())
                                && e.contains(&"192.168.0.0/16".to_string())
                        })
                })
            })
        })
    });
    assert!(
        internet_rule.is_some(),
        "Internet egress should use custom denied CIDRs"
    );
}

#[test]
fn test_networkpolicy_custom_egress_rules() {
    let custom_rule = serde_json::json!({
        "to": [{
            "ipBlock": {
                "cidr": "10.0.0.0/8"
            }
        }],
        "ports": [{
            "protocol": "TCP",
            "port": 443
        }]
    });

    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("sonarr".into()),
            namespace: Some("media".into()),
            uid: Some("uid-np-custom-egress".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            network_policy_config: Some(NetworkPolicyConfig {
                allow_same_namespace: true,
                allow_dns: true,
                allow_internet_egress: false,
                denied_cidr_blocks: vec![],
                custom_egress_rules: vec![custom_rule],
            }),
            ..Default::default()
        },
        status: None,
    };

    let np = servarr_resources::networkpolicy::build(&app, None).unwrap();
    let spec = np.spec.unwrap();
    let egress = spec.egress.unwrap();

    // Should have the custom egress rule (same-ns + DNS + custom = 3 rules)
    assert_eq!(
        egress.len(),
        3,
        "Should have same-ns, DNS, and custom egress rules"
    );

    let custom = &egress[2];
    let to = custom.to.as_ref().unwrap();
    assert!(
        to[0]
            .ip_block
            .as_ref()
            .is_some_and(|ip| ip.cidr == "10.0.0.0/8")
    );
}

#[test]
fn test_networkpolicy_ssh_bastion_nfs_egress() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion".into()),
            namespace: Some("infra".into()),
            uid: Some("uid-np-nfs".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![],
                ..Default::default()
            })),
            persistence: Some(PersistenceSpec {
                volumes: vec![PvcVolume {
                    name: "host-keys".into(),
                    mount_path: "/etc/ssh/keys".into(),
                    access_mode: "ReadWriteOnce".into(),
                    size: "10Mi".into(),
                    storage_class: String::new(),
                    existing_claim_name: None,
                    allow_cluster_default: false,
                }],
                nfs_mounts: vec![NfsMount {
                    name: "media".into(),
                    server: "192.168.1.100".into(),
                    path: "/exports/media".into(),
                    mount_path: "/media".into(),
                    read_only: true,
                }],
                ..Default::default()
            }),
            ..Default::default()
        },
        status: None,
    };

    let np = servarr_resources::networkpolicy::build(&app, None).unwrap();
    let spec = np.spec.unwrap();
    let egress = spec.egress.unwrap();

    // Should have an NFS egress rule (port 2049 TCP to private CIDRs)
    let nfs_rule = egress.iter().find(|r| {
        r.ports.as_ref().is_some_and(|ports| {
            ports.iter().any(|p| {
                p.port == Some(k8s_openapi::apimachinery::pkg::util::intstr::IntOrString::Int(2049))
            })
        })
    });
    assert!(
        nfs_rule.is_some(),
        "SSH bastion with NFS mounts should have NFS egress rule"
    );
}

#[test]
fn test_networkpolicy_allow_dns_false() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("sonarr".into()),
            namespace: Some("media".into()),
            uid: Some("uid-np-nodns".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            network_policy_config: Some(NetworkPolicyConfig {
                allow_same_namespace: true,
                allow_dns: false,
                allow_internet_egress: false,
                denied_cidr_blocks: vec![],
                custom_egress_rules: vec![],
            }),
            ..Default::default()
        },
        status: None,
    };

    let np = servarr_resources::networkpolicy::build(&app, None).unwrap();
    let spec = np.spec.unwrap();
    let egress = spec.egress.unwrap();

    // Only same-namespace egress, no DNS rule
    assert_eq!(
        egress.len(),
        1,
        "With allow_dns=false, should only have same-ns egress"
    );

    // Verify no DNS port 53 rule
    let has_dns = egress.iter().any(|r| {
        r.ports.as_ref().is_some_and(|ports| {
            ports.iter().any(|p| {
                p.port == Some(k8s_openapi::apimachinery::pkg::util::intstr::IntOrString::Int(53))
            })
        })
    });
    assert!(
        !has_dns,
        "Should not have DNS egress rule when allow_dns=false"
    );
}

// ============================================================
// common.rs coverage tests
// ============================================================

#[test]
fn test_common_app_name_returns_metadata_name() {
    let app = make_app(AppType::Sonarr);
    let name = servarr_resources::common::app_name(&app);
    assert_eq!(name, "test-app");
}

#[test]
fn test_common_app_name_returns_unknown_when_no_name() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: None,
            namespace: Some("media".into()),
            uid: Some("uid-noname".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            ..Default::default()
        },
        status: None,
    };
    let name = servarr_resources::common::app_name(&app);
    assert_eq!(name, "unknown");
}

#[test]
fn test_common_app_namespace_returns_metadata_namespace() {
    let app = make_app(AppType::Sonarr);
    let ns = servarr_resources::common::app_namespace(&app);
    assert_eq!(ns, "media");
}

#[test]
fn test_common_app_namespace_returns_default_when_no_ns() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("test-app".into()),
            namespace: None,
            uid: Some("uid-nons".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            ..Default::default()
        },
        status: None,
    };
    let ns = servarr_resources::common::app_namespace(&app);
    assert_eq!(ns, "default");
}

#[test]
fn test_common_labels_basic() {
    let app = make_app(AppType::Radarr);
    let labels = servarr_resources::common::labels(&app);

    assert_eq!(labels["app.kubernetes.io/name"], "radarr");
    assert_eq!(labels["app.kubernetes.io/instance"], "test-app");
    assert_eq!(labels["app.kubernetes.io/managed-by"], "servarr-operator");
    assert_eq!(labels["servarr.dev/app"], "radarr");
    // No instance label when spec.instance is None
    assert!(!labels.contains_key("servarr.dev/instance"));
}

#[test]
fn test_common_labels_with_instance() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("sonarr-4k".into()),
            namespace: Some("media".into()),
            uid: Some("uid-inst".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            instance: Some("4k".into()),
            ..Default::default()
        },
        status: None,
    };
    let labels = servarr_resources::common::labels(&app);
    assert_eq!(labels["servarr.dev/instance"], "4k");
}

#[test]
fn test_common_selector_labels() {
    let app = make_app(AppType::Lidarr);
    let sel = servarr_resources::common::selector_labels(&app);

    assert_eq!(sel.len(), 2);
    assert_eq!(sel["app.kubernetes.io/name"], "lidarr");
    assert_eq!(sel["app.kubernetes.io/instance"], "test-app");
}

#[test]
fn test_common_child_name_empty_suffix() {
    let app = make_app(AppType::Sonarr);
    let name = servarr_resources::common::child_name(&app, "");
    assert_eq!(name, "test-app");
}

#[test]
fn test_common_child_name_with_suffix() {
    let app = make_app(AppType::Sonarr);
    let name = servarr_resources::common::child_name(&app, "config");
    assert_eq!(name, "test-app-config");
}

#[test]
fn test_common_name_for_alias() {
    let app = make_app(AppType::Sonarr);
    let name = servarr_resources::common::name_for(&app, "downloads");
    assert_eq!(name, "test-app-downloads");
}

#[test]
fn test_common_namespace_alias() {
    let app = make_app(AppType::Sonarr);
    let ns = servarr_resources::common::namespace(&app);
    assert_eq!(ns, "media");
}

#[test]
fn test_common_metadata_sets_all_fields() {
    let app = make_app(AppType::Sonarr);
    let meta = servarr_resources::common::metadata(&app, "config");

    assert_eq!(meta.name.as_deref(), Some("test-app-config"));
    assert_eq!(meta.namespace.as_deref(), Some("media"));
    assert!(meta.labels.is_some());
    assert!(meta.owner_references.is_some());

    let owner_refs = meta.owner_references.unwrap();
    assert_eq!(owner_refs.len(), 1);
    assert_eq!(owner_refs[0].uid, "test-uid-123");
}

#[test]
fn test_common_metadata_no_suffix() {
    let app = make_app(AppType::Sonarr);
    let meta = servarr_resources::common::metadata(&app, "");
    assert_eq!(meta.name.as_deref(), Some("test-app"));
}

#[test]
fn test_common_owner_reference() {
    let app = make_app(AppType::Sonarr);
    let owner_ref = servarr_resources::common::owner_reference(&app);
    assert_eq!(owner_ref.uid, "test-uid-123");
    assert!(owner_ref.controller.unwrap_or(false));
}

#[test]
fn test_common_owner_ref_alias() {
    let app = make_app(AppType::Sonarr);
    let owner_ref = servarr_resources::common::owner_ref(&app);
    assert_eq!(owner_ref.uid, "test-uid-123");
}

// ============================================================
// service.rs coverage tests
// ============================================================

#[test]
fn test_service_builder_radarr_default_port() {
    let app = make_app(AppType::Radarr);
    let svc = servarr_resources::service::build(&app).unwrap();

    let spec = svc.spec.unwrap();
    let ports = spec.ports.unwrap();
    assert_eq!(ports.len(), 1);
    assert_eq!(ports[0].port, 7878);
    assert_eq!(ports[0].name.as_deref(), Some("http"));
    assert_eq!(ports[0].protocol.as_deref(), Some("TCP"));
}

#[test]
fn test_service_builder_sonarr_default_port() {
    let app = make_app(AppType::Sonarr);
    let svc = servarr_resources::service::build(&app).unwrap();

    let spec = svc.spec.unwrap();
    let ports = spec.ports.unwrap();
    assert_eq!(ports.len(), 1);
    assert_eq!(ports[0].port, 8989);
}

#[test]
fn test_service_builder_prowlarr_default_port() {
    let app = make_app(AppType::Prowlarr);
    let svc = servarr_resources::service::build(&app).unwrap();

    let spec = svc.spec.unwrap();
    let ports = spec.ports.unwrap();
    assert_eq!(ports.len(), 1);
    assert_eq!(ports[0].port, 9696);
}

#[test]
fn test_service_builder_transmission_with_peer_port() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("transmission".into()),
            namespace: Some("media".into()),
            uid: Some("uid-svc-tx".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Transmission,
            app_config: Some(AppConfig::Transmission(TransmissionConfig {
                peer_port: Some(PeerPortConfig {
                    port: 51413,
                    host_port: false,
                    ..Default::default()
                }),
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    };

    let svc = servarr_resources::service::build(&app).unwrap();
    let spec = svc.spec.unwrap();
    let ports = spec.ports.unwrap();

    // Should have the main port + peer-tcp + peer-udp = 3 ports
    assert_eq!(ports.len(), 3);
    assert!(
        ports
            .iter()
            .any(|p| p.name.as_deref() == Some("peer-tcp") && p.port == 51413)
    );
    assert!(
        ports
            .iter()
            .any(|p| p.name.as_deref() == Some("peer-udp") && p.port == 51413)
    );
}

#[test]
fn test_service_builder_selector_labels() {
    let app = make_app(AppType::Sonarr);
    let svc = servarr_resources::service::build(&app).unwrap();

    let spec = svc.spec.unwrap();
    let selector = spec.selector.unwrap();
    assert_eq!(selector["app.kubernetes.io/name"], "sonarr");
    assert_eq!(selector["app.kubernetes.io/instance"], "test-app");
}

#[test]
fn test_service_builder_clusterip_type() {
    let app = make_app(AppType::Sonarr);
    let svc = servarr_resources::service::build(&app).unwrap();

    let spec = svc.spec.unwrap();
    assert_eq!(spec.type_.as_deref(), Some("ClusterIP"));
}

#[test]
fn test_service_builder_owner_references() {
    let app = make_app(AppType::Sonarr);
    let svc = servarr_resources::service::build(&app).unwrap();

    let owner_refs = svc.metadata.owner_references.unwrap();
    assert_eq!(owner_refs.len(), 1);
    assert_eq!(owner_refs[0].uid, "test-uid-123");
}

#[test]
fn test_networkpolicy_allow_same_namespace_false() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("sonarr".into()),
            namespace: Some("media".into()),
            uid: Some("uid-np-nons".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            network_policy_config: Some(NetworkPolicyConfig {
                allow_same_namespace: false,
                allow_dns: true,
                allow_internet_egress: false,
                denied_cidr_blocks: vec![],
                custom_egress_rules: vec![],
            }),
            ..Default::default()
        },
        status: None,
    };

    let np = servarr_resources::networkpolicy::build(&app, None).unwrap();
    let spec = np.spec.unwrap();
    let ingress = spec.ingress.unwrap();

    // With allow_same_namespace=false, no gateway, no SSH, no peer port:
    // ingress should be empty
    assert!(
        ingress.is_empty(),
        "With allow_same_namespace=false and no other ingress sources, ingress rules should be empty"
    );
}

// ---------------------------------------------------------------------------
// Cleanuparr first-run bootstrap NetworkPolicy (#973)
// ---------------------------------------------------------------------------

#[test]
fn test_networkpolicy_cleanuparr_bootstrap_restricts_to_operator() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("cleanuparr".into()),
            namespace: Some("media".into()),
            uid: Some("uid-np-bootstrap".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Cleanuparr,
            admin_credentials: Some(AdminCredentialsSpec {
                secret_name: "cleanuparr-admin".into(),
            }),
            ..Default::default()
        },
        status: None, // No BootstrapReady condition → bootstrap pending
    };

    let np = servarr_resources::networkpolicy::build(&app, Some("operator-ns")).unwrap();
    let spec = np.spec.unwrap();
    let ingress = spec.ingress.unwrap();

    // Should have exactly one rule: operator-only
    assert_eq!(
        ingress.len(),
        1,
        "Bootstrap-pending Cleanuparr should have exactly one ingress rule"
    );

    let rule = &ingress[0];
    let peers = rule.from.as_ref().expect("rule should have from peers");
    assert_eq!(peers.len(), 1);
    let peer = &peers[0];

    // namespaceSelector should match the operator namespace
    let ns_sel = peer
        .namespace_selector
        .as_ref()
        .expect("should have namespace_selector");
    let ns_labels = ns_sel
        .match_labels
        .as_ref()
        .expect("namespace_selector should have match_labels");
    assert_eq!(
        ns_labels.get("kubernetes.io/metadata.name"),
        Some(&"operator-ns".to_string())
    );

    // podSelector should match operator pods
    let pod_sel = peer
        .pod_selector
        .as_ref()
        .expect("should have pod_selector");
    let pod_labels = pod_sel
        .match_labels
        .as_ref()
        .expect("pod_selector should have match_labels");
    assert_eq!(
        pod_labels.get("app.kubernetes.io/name"),
        Some(&"servarr-operator".to_string())
    );
}

#[test]
fn test_networkpolicy_cleanuparr_bootstrap_ready_opens_normal_ingress() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("cleanuparr".into()),
            namespace: Some("media".into()),
            uid: Some("uid-np-bootstrap-ready".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Cleanuparr,
            admin_credentials: Some(AdminCredentialsSpec {
                secret_name: "cleanuparr-admin".into(),
            }),
            ..Default::default()
        },
        status: Some(ServarrAppStatus {
            conditions: vec![Condition {
                condition_type: "BootstrapReady".into(),
                status: "True".into(),
                ..Default::default()
            }],
            ..Default::default()
        }),
    };

    let np = servarr_resources::networkpolicy::build(&app, Some("operator-ns")).unwrap();
    let spec = np.spec.unwrap();
    let ingress = spec.ingress.unwrap();

    // Should have the normal same-namespace rule, not the operator-only rule
    let same_ns_rule = ingress.iter().find(|r| {
        r.from.as_ref().is_some_and(|peers| {
            peers.iter().any(|p| {
                p.pod_selector
                    .as_ref()
                    .is_some_and(|sel| sel.match_labels.is_none())
            })
        })
    });
    assert!(
        same_ns_rule.is_some(),
        "Bootstrap-ready Cleanuparr should have the normal same-namespace ingress rule"
    );

    // Should NOT have the operator-only rule
    let operator_rule = ingress.iter().find(|r| {
        r.from.as_ref().is_some_and(|peers| {
            peers.iter().any(|p| {
                p.namespace_selector.as_ref().is_some_and(|ns| {
                    ns.match_labels.as_ref().is_some_and(|labels| {
                        labels.get("kubernetes.io/metadata.name")
                            == Some(&"operator-ns".to_string())
                    })
                })
            })
        })
    });
    assert!(
        operator_rule.is_none(),
        "Bootstrap-ready Cleanuparr should not have the operator-only ingress rule"
    );
}

#[test]
fn test_networkpolicy_cleanuparr_bootstrap_no_operator_namespace_falls_back() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("cleanuparr".into()),
            namespace: Some("media".into()),
            uid: Some("uid-np-bootstrap-no-ns".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Cleanuparr,
            admin_credentials: Some(AdminCredentialsSpec {
                secret_name: "cleanuparr-admin".into(),
            }),
            ..Default::default()
        },
        status: None, // No BootstrapReady condition → bootstrap pending
    };

    // operator_namespace = None → graceful degradation to normal rules
    let np = servarr_resources::networkpolicy::build(&app, None).unwrap();
    let spec = np.spec.unwrap();
    let ingress = spec.ingress.unwrap();

    // Should have the normal same-namespace rule (default config allows it)
    let same_ns_rule = ingress.iter().find(|r| {
        r.from.as_ref().is_some_and(|peers| {
            peers.iter().any(|p| {
                p.pod_selector
                    .as_ref()
                    .is_some_and(|sel| sel.match_labels.is_none())
            })
        })
    });
    assert!(
        same_ns_rule.is_some(),
        "Without OPERATOR_NAMESPACE, bootstrap-pending Cleanuparr should fall back to normal rules"
    );
}

#[test]
fn test_networkpolicy_non_cleanuparr_ignores_operator_namespace() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("sonarr".into()),
            namespace: Some("media".into()),
            uid: Some("uid-np-non-cleanuparr".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            ..Default::default()
        },
        status: None,
    };

    // operator_namespace is set, but the app is not Cleanuparr → normal rules
    let np = servarr_resources::networkpolicy::build(&app, Some("operator-ns")).unwrap();
    let spec = np.spec.unwrap();
    let ingress = spec.ingress.unwrap();

    // Should have the normal same-namespace rule
    let same_ns_rule = ingress.iter().find(|r| {
        r.from.as_ref().is_some_and(|peers| {
            peers.iter().any(|p| {
                p.pod_selector
                    .as_ref()
                    .is_some_and(|sel| sel.match_labels.is_none())
            })
        })
    });
    assert!(
        same_ns_rule.is_some(),
        "Non-Cleanuparr app should have normal ingress rules regardless of operator_namespace"
    );

    // Should NOT have the operator-only rule
    let operator_rule = ingress.iter().find(|r| {
        r.from.as_ref().is_some_and(|peers| {
            peers.iter().any(|p| {
                p.namespace_selector.as_ref().is_some_and(|ns| {
                    ns.match_labels.as_ref().is_some_and(|labels| {
                        labels.get("kubernetes.io/metadata.name")
                            == Some(&"operator-ns".to_string())
                    })
                })
            })
        })
    });
    assert!(
        operator_rule.is_none(),
        "Non-Cleanuparr app should not have the operator-only ingress rule"
    );
}

// ---------------------------------------------------------------------------
// SSH Bastion advanced env vars (tcp_forwarding, gateway_ports, disable_sftp, motd)
// ---------------------------------------------------------------------------

#[test]
fn test_deployment_ssh_bastion_advanced_env_vars() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion-advanced".into()),
            namespace: Some("infra".into()),
            uid: Some("uid-ssh-adv".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![SshUser {
                    name: "admin".into(),
                    uid: 1000,
                    gid: 1000,
                    mode: SshMode::Shell,
                    restricted_rsync: None,
                    shell: None,
                    public_keys: "ssh-ed25519 AAAA".into(),
                }],
                tcp_forwarding: true,
                gateway_ports: true,
                disable_sftp: true,
                motd: "Welcome to bastion".into(),
                sftp_chroot: "/chroot".into(),
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    };

    let deploy = build_deployment(&app);
    let pod_spec = deploy.spec.unwrap().template.spec.unwrap();
    let container = &pod_spec.containers[0];
    let env = container.env.as_ref().unwrap();

    let find_env = |name: &str| -> Option<String> {
        env.iter()
            .find(|e| e.name == name)
            .and_then(|e| e.value.clone())
    };

    assert_eq!(find_env("TCP_FORWARDING"), Some("true".into()));
    assert_eq!(find_env("GATEWAY_PORTS"), Some("true".into()));
    assert_eq!(find_env("DISABLE_SFTP"), Some("true".into()));
    assert_eq!(find_env("MOTD"), Some("Welcome to bastion".into()));
    assert_eq!(find_env("SFTP_CHROOT"), Some("/chroot".into()));
}

#[test]
fn test_deployment_ssh_bastion_managed_env_ignored() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion-env".into()),
            namespace: Some("infra".into()),
            uid: Some("uid-ssh-env".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![SshUser {
                    name: "user1".into(),
                    uid: 1000,
                    gid: 1000,
                    mode: SshMode::Shell,
                    restricted_rsync: None,
                    shell: None,
                    public_keys: "ssh-ed25519 AAAA".into(),
                }],
                ..Default::default()
            })),
            env: vec![
                servarr_crds::EnvVar {
                    name: "SSH_USERS".into(),
                    value: "SHOULD_BE_IGNORED".into(),
                },
                servarr_crds::EnvVar {
                    name: "CUSTOM_VAR".into(),
                    value: "allowed".into(),
                },
            ],
            ..Default::default()
        },
        status: None,
    };

    let deploy = build_deployment(&app);
    let pod_spec = deploy.spec.unwrap().template.spec.unwrap();
    let container = &pod_spec.containers[0];
    let env = container.env.as_ref().unwrap();

    // SSH_USERS should be set by the operator, not the user override
    let ssh_users = env.iter().find(|e| e.name == "SSH_USERS").unwrap();
    assert_ne!(
        ssh_users.value.as_deref(),
        Some("SHOULD_BE_IGNORED"),
        "SSH_USERS should not accept user override"
    );

    // CUSTOM_VAR should be allowed
    let custom = env.iter().find(|e| e.name == "CUSTOM_VAR").unwrap();
    assert_eq!(custom.value.as_deref(), Some("allowed"));
}

#[test]
fn test_deployment_ssh_bastion_host_keys_preserved_with_nfs_mounts() {
    // Regression test: when a ServarrApp for SshBastion has persistence set
    // (e.g. injected by a MediaStack with NFS mounts in stack defaults), the
    // app-type-default host-keys PVC must still appear in the deployment.
    // Previously, the host-keys volume was dropped because deployment.rs used
    // unwrap_or — taking the spec persistence wholesale and discarding the
    // app-type defaults entirely.
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("media-ssh-bastion".into()),
            namespace: Some("media".into()),
            uid: Some("uid-ssh-nfs".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            // Persistence set by MediaStack stack defaults: NFS mounts only,
            // no explicit PVC volumes.
            persistence: Some(PersistenceSpec {
                volumes: vec![],
                nfs_mounts: vec![
                    NfsMount {
                        name: "media".into(),
                        server: "nas.local".into(),
                        path: "/volume1/media".into(),
                        mount_path: "/media".into(),
                        read_only: false,
                    },
                    NfsMount {
                        name: "downloads".into(),
                        server: "nas.local".into(),
                        path: "/volume1/downloads".into(),
                        mount_path: "/downloads".into(),
                        read_only: false,
                    },
                ],
                ..Default::default()
            }),
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![SshUser {
                    name: "admin".into(),
                    uid: 1000,
                    gid: 1000,
                    mode: SshMode::Sftp,
                    restricted_rsync: None,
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

    let volumes = pod_spec.volumes.as_ref().expect("pod should have volumes");

    // host-keys PVC must be present despite NFS mounts being set in the spec.
    assert!(
        volumes.iter().any(|v| v.name == "host-keys"),
        "host-keys PVC volume must be present even when spec.persistence contains NFS mounts; \
         got volumes: {:?}",
        volumes.iter().map(|v| &v.name).collect::<Vec<_>>()
    );

    // NFS mounts from the spec must also be present.
    assert!(
        volumes.iter().any(|v| v.name == "nfs-media"),
        "nfs-media volume must be present"
    );
    assert!(
        volumes.iter().any(|v| v.name == "nfs-downloads"),
        "nfs-downloads volume must be present"
    );

    // generate-host-keys init container must be present and able to mount host-keys.
    let init = pod_spec
        .init_containers
        .as_ref()
        .expect("should have init containers");
    assert!(
        init.iter().any(|c| c.name == "generate-host-keys"),
        "generate-host-keys init container must be present"
    );
}

// ---------------------------------------------------------------------------
// NFS server resource builders
// ---------------------------------------------------------------------------

fn make_owner_ref() -> k8s_openapi::apimachinery::pkg::apis::meta::v1::OwnerReference {
    k8s_openapi::apimachinery::pkg::apis::meta::v1::OwnerReference {
        api_version: "servarr.dev/v1alpha1".to_string(),
        kind: "MediaStack".to_string(),
        name: "mystack".to_string(),
        uid: "stack-uid-1".to_string(),
        controller: Some(true),
        block_owner_deletion: Some(true),
    }
}

#[test]
fn test_nfs_server_statefulset_name_and_namespace() {
    let nfs = NfsServerSpec::default();
    let ss = servarr_resources::nfs_server::build_statefulset(
        "mystack",
        "media",
        &nfs,
        make_owner_ref(),
    );
    assert_eq!(ss.metadata.name.as_deref(), Some("mystack-nfs-server"));
    assert_eq!(ss.metadata.namespace.as_deref(), Some("media"));
}

#[test]
fn test_nfs_server_statefulset_replicas_and_service_name() {
    let nfs = NfsServerSpec::default();
    let ss = servarr_resources::nfs_server::build_statefulset(
        "mystack",
        "media",
        &nfs,
        make_owner_ref(),
    );
    let spec = ss.spec.unwrap();
    assert_eq!(spec.replicas, Some(1));
    assert_eq!(spec.service_name.as_deref(), Some("mystack-nfs-server"));
}

#[test]
fn test_nfs_server_statefulset_port_2049() {
    let nfs = NfsServerSpec::default();
    let ss = servarr_resources::nfs_server::build_statefulset(
        "mystack",
        "media",
        &nfs,
        make_owner_ref(),
    );
    let spec = ss.spec.unwrap();
    let pod_spec = spec.template.spec.unwrap();
    let container = &pod_spec.containers[0];
    let ports = container.ports.as_ref().unwrap();
    assert!(
        ports.iter().any(|p| p.container_port == 2049),
        "NFS server must expose port 2049"
    );
}

#[test]
fn test_nfs_server_statefulset_export_dir_mount() {
    let nfs = NfsServerSpec::default();
    let ss = servarr_resources::nfs_server::build_statefulset(
        "mystack",
        "media",
        &nfs,
        make_owner_ref(),
    );
    let spec = ss.spec.unwrap();
    let pod_spec = spec.template.spec.unwrap();
    let container = &pod_spec.containers[0];
    let mounts = container.volume_mounts.as_ref().unwrap();
    assert!(
        mounts.iter().any(|m| m.mount_path == "/nfsshare"),
        "data volume must be mounted at /nfsshare"
    );
}

#[test]
fn test_nfs_server_statefulset_volume_claim_template_storage_size() {
    let nfs = NfsServerSpec {
        storage_size: "500Gi".to_string(),
        storage_class: Some("fast-ssd".to_string()),
        ..Default::default()
    };
    let ss = servarr_resources::nfs_server::build_statefulset(
        "mystack",
        "media",
        &nfs,
        make_owner_ref(),
    );
    let spec = ss.spec.unwrap();
    let vclaim = &spec.volume_claim_templates.unwrap()[0];
    let pvc_spec = vclaim.spec.as_ref().unwrap();
    assert_eq!(pvc_spec.storage_class_name.as_deref(), Some("fast-ssd"));
    let storage = pvc_spec
        .resources
        .as_ref()
        .unwrap()
        .requests
        .as_ref()
        .unwrap()
        .get("storage")
        .unwrap();
    assert_eq!(storage.0, "500Gi");
}

#[test]
fn test_nfs_server_statefulset_custom_image() {
    let nfs = NfsServerSpec {
        image: Some(ImageSpec {
            repository: "my-registry/nfs-server".to_string(),
            tag: "v2".to_string(),
            digest: String::new(),
            pull_policy: "IfNotPresent".to_string(),
        }),
        ..Default::default()
    };
    let ss = servarr_resources::nfs_server::build_statefulset(
        "mystack",
        "media",
        &nfs,
        make_owner_ref(),
    );
    let spec = ss.spec.unwrap();
    let container = &spec.template.spec.unwrap().containers[0];
    assert_eq!(
        container.image.as_deref(),
        Some("my-registry/nfs-server:v2")
    );
}

#[test]
fn test_nfs_server_service_name_and_namespace() {
    let svc = servarr_resources::nfs_server::build_service("mystack", "media", make_owner_ref());
    assert_eq!(svc.metadata.name.as_deref(), Some("mystack-nfs-server"));
    assert_eq!(svc.metadata.namespace.as_deref(), Some("media"));
}

#[test]
fn test_nfs_server_service_port_2049() {
    let svc = servarr_resources::nfs_server::build_service("mystack", "media", make_owner_ref());
    let spec = svc.spec.unwrap();
    // Headless service (clusterIP: None) so DNS returns the pod IP directly,
    // allowing the kubelet to reach the NFS server without cluster DNS.
    assert_eq!(spec.cluster_ip.as_deref(), Some("None"));
    let ports = spec.ports.unwrap();
    assert!(
        ports.iter().any(|p| p.port == 2049),
        "NFS service must expose port 2049"
    );
}

#[test]
fn test_nfs_server_service_selector_labels() {
    let svc = servarr_resources::nfs_server::build_service("mystack", "media", make_owner_ref());
    let selector = svc.spec.unwrap().selector.unwrap();
    assert_eq!(
        selector.get("servarr.dev/stack").map(|s| s.as_str()),
        Some("mystack")
    );
    assert_eq!(
        selector.get("servarr.dev/component").map(|s| s.as_str()),
        Some("nfs-server")
    );
}

#[test]
fn test_deployment_no_gpu_no_node_selector() {
    let app = make_app(AppType::Sonarr);
    let deploy = build_deployment(&app);
    let pod_spec = deploy.spec.unwrap().template.spec.unwrap();
    assert!(
        pod_spec.node_selector.is_none(),
        "no GPU spec should produce no nodeSelector"
    );
}

#[test]
fn test_deployment_intel_gpu_adds_nfd_node_selector() {
    let mut app = make_app(AppType::Jellyfin);
    app.spec.gpu = Some(servarr_crds::GpuSpec {
        intel: Some(1),
        ..Default::default()
    });
    let deploy = build_deployment(&app);
    let pod_spec = deploy.spec.unwrap().template.spec.unwrap();
    let sel = pod_spec
        .node_selector
        .expect("nodeSelector must be set for Intel GPU");
    assert_eq!(
        sel.get("gpu.intel.com/i915").map(|s| s.as_str()),
        Some("true")
    );
    assert!(!sel.contains_key("gpu.nvidia.com/present"));
    assert!(!sel.contains_key("gpu.amd.com/present"));
}

#[test]
fn test_deployment_nvidia_gpu_adds_nfd_node_selector() {
    let mut app = make_app(AppType::Jellyfin);
    app.spec.gpu = Some(servarr_crds::GpuSpec {
        nvidia: Some(1),
        ..Default::default()
    });
    let deploy = build_deployment(&app);
    let pod_spec = deploy.spec.unwrap().template.spec.unwrap();
    let sel = pod_spec
        .node_selector
        .expect("nodeSelector must be set for NVIDIA GPU");
    assert_eq!(
        sel.get("gpu.nvidia.com/present").map(|s| s.as_str()),
        Some("true")
    );
    assert!(!sel.contains_key("gpu.intel.com/i915"));
    assert!(!sel.contains_key("gpu.amd.com/present"));
}

#[test]
fn test_deployment_amd_gpu_adds_nfd_node_selector() {
    let mut app = make_app(AppType::Jellyfin);
    app.spec.gpu = Some(servarr_crds::GpuSpec {
        amd: Some(1),
        ..Default::default()
    });
    let deploy = build_deployment(&app);
    let pod_spec = deploy.spec.unwrap().template.spec.unwrap();
    let sel = pod_spec
        .node_selector
        .expect("nodeSelector must be set for AMD GPU");
    assert_eq!(
        sel.get("gpu.amd.com/present").map(|s| s.as_str()),
        Some("true")
    );
    assert!(!sel.contains_key("gpu.intel.com/i915"));
    assert!(!sel.contains_key("gpu.nvidia.com/present"));
}

#[test]
fn test_deployment_user_node_selector_preserved_with_gpu() {
    let mut app = make_app(AppType::Jellyfin);
    app.spec.gpu = Some(servarr_crds::GpuSpec {
        intel: Some(1),
        ..Default::default()
    });
    app.spec.scheduling = Some(servarr_crds::NodeScheduling {
        node_selector: std::collections::BTreeMap::from([(
            "kubernetes.io/hostname".into(),
            "my-node".into(),
        )]),
        ..Default::default()
    });
    let deploy = build_deployment(&app);
    let pod_spec = deploy.spec.unwrap().template.spec.unwrap();
    let sel = pod_spec.node_selector.expect("nodeSelector must be set");
    assert_eq!(
        sel.get("gpu.intel.com/i915").map(|s| s.as_str()),
        Some("true")
    );
    assert_eq!(
        sel.get("kubernetes.io/hostname").map(|s| s.as_str()),
        Some("my-node")
    );
}

// ---------------------------------------------------------------------------
// adminCredentials env var injection
// ---------------------------------------------------------------------------

fn find_env<'a>(
    env: &'a [k8s_openapi::api::core::v1::EnvVar],
    name: &str,
) -> Option<&'a k8s_openapi::api::core::v1::EnvVar> {
    env.iter().find(|e| e.name == name)
}

fn get_env(app: &ServarrApp) -> Vec<k8s_openapi::api::core::v1::EnvVar> {
    let deploy =
        servarr_resources::deployment::build(app, &std::collections::HashMap::new()).unwrap();
    deploy
        .spec
        .unwrap()
        .template
        .spec
        .unwrap()
        .containers
        .into_iter()
        .next()
        .unwrap()
        .env
        .unwrap_or_default()
}

#[test]
fn test_admin_credentials_sonarr_no_auth_env_vars() {
    // Auth is configured via PUT /api/v3/config/host, not env vars.
    // Env var injection caused Sonarr to store plaintext passwords (not BCrypt-hashed),
    // making login always fail.
    let mut app = make_app(AppType::Sonarr);
    app.spec.admin_credentials = Some(AdminCredentialsSpec {
        secret_name: "my-admin".into(),
    });
    let env = get_env(&app);

    assert!(find_env(&env, "SONARR__AUTH__USERNAME").is_none());
    assert!(find_env(&env, "SONARR__AUTH__PASSWORD").is_none());
    assert!(find_env(&env, "SONARR__AUTH__METHOD").is_none());
}

#[test]
fn test_admin_credentials_radarr_no_auth_env_vars() {
    let mut app = make_app(AppType::Radarr);
    app.spec.admin_credentials = Some(AdminCredentialsSpec {
        secret_name: "radarr-creds".into(),
    });
    let env = get_env(&app);

    assert!(find_env(&env, "RADARR__AUTH__USERNAME").is_none());
    assert!(find_env(&env, "RADARR__AUTH__PASSWORD").is_none());
    assert!(find_env(&env, "RADARR__AUTH__METHOD").is_none());
}

#[test]
fn test_admin_credentials_lidarr_no_auth_env_vars() {
    let mut app = make_app(AppType::Lidarr);
    app.spec.admin_credentials = Some(AdminCredentialsSpec {
        secret_name: "lidarr-creds".into(),
    });
    let env = get_env(&app);

    assert!(find_env(&env, "LIDARR__AUTH__USERNAME").is_none());
    assert!(find_env(&env, "LIDARR__AUTH__PASSWORD").is_none());
    assert!(find_env(&env, "LIDARR__AUTH__METHOD").is_none());
}

#[test]
fn test_admin_credentials_prowlarr_no_auth_env_vars() {
    let mut app = make_app(AppType::Prowlarr);
    app.spec.admin_credentials = Some(AdminCredentialsSpec {
        secret_name: "prowlarr-creds".into(),
    });
    let env = get_env(&app);

    assert!(find_env(&env, "PROWLARR__AUTH__USERNAME").is_none());
    assert!(find_env(&env, "PROWLARR__AUTH__PASSWORD").is_none());
    assert!(find_env(&env, "PROWLARR__AUTH__METHOD").is_none());
}

#[test]
fn test_admin_credentials_not_set_no_auth_env_vars() {
    let app = make_app(AppType::Sonarr);
    // admin_credentials defaults to None
    let env = get_env(&app);

    assert!(find_env(&env, "SONARR__AUTH__USERNAME").is_none());
    assert!(find_env(&env, "SONARR__AUTH__PASSWORD").is_none());
    assert!(find_env(&env, "SONARR__AUTH__METHOD").is_none());
}

/// Verify that DynamicObject serializes apiVersion and kind correctly after the
/// from_value() round-trip used in httproute::build and certificate::build.
/// If apiVersion/kind are missing, SSA patches fail with "invalid object type: /, Kind=".
#[test]
fn test_dynamic_object_serialization_preserves_type_meta() {
    let route_json = serde_json::json!({
        "apiVersion": "gateway.networking.k8s.io/v1",
        "kind": "HTTPRoute",
        "metadata": {"name": "test", "namespace": "test-ns"},
        "spec": {"rules": []}
    });
    let route: kube::api::DynamicObject =
        serde_json::from_value(route_json).expect("from_value should succeed");
    let serialized = serde_json::to_value(&route).expect("to_value should succeed");

    assert_eq!(
        serialized["apiVersion"].as_str(),
        Some("gateway.networking.k8s.io/v1"),
        "apiVersion must survive DynamicObject round-trip"
    );
    assert_eq!(
        serialized["kind"].as_str(),
        Some("HTTPRoute"),
        "kind must survive DynamicObject round-trip"
    );
}

/// Same check for httproute::build output.
#[test]
fn test_httproute_ssa_body_has_type_meta() {
    use servarr_crds::{GatewayParentRef, GatewaySpec, RouteType};
    let app = ServarrApp {
        metadata: k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta {
            name: Some("test-app".into()),
            namespace: Some("media".into()),
            uid: Some("test-uid".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sonarr,
            gateway: Some(GatewaySpec {
                enabled: Some(true),
                route_type: Some(RouteType::Http),
                parent_refs: vec![GatewayParentRef {
                    name: "test-gw".into(),
                    namespace: String::new(),
                    section_name: String::new(),
                }],
                hosts: vec!["sonarr.example.com".into()],
                ..Default::default()
            }),
            ..Default::default()
        },
        status: None,
    };

    let route = servarr_resources::httproute::build(&app)
        .unwrap()
        .expect("should build HTTPRoute");
    let body = serde_json::to_value(&route).expect("should serialize");

    assert_eq!(
        body["apiVersion"].as_str(),
        Some("gateway.networking.k8s.io/v1"),
        "SSA body must contain apiVersion"
    );
    assert_eq!(
        body["kind"].as_str(),
        Some("HTTPRoute"),
        "SSA body must contain kind"
    );
}

/// Issue #49: SshBastion should default to Tcp routeType for gateway.
/// SSH is a raw TCP protocol, so HTTPRoute doesn't work. When gateway is
/// enabled on SshBastion without explicit routeType, it should default to Tcp.
#[test]
fn test_sshbastion_gateway_defaults_to_tcp() {
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion".into()),
            namespace: Some("media".into()),
            uid: Some("test-uid-bastion".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            // Gateway enabled, but routeType NOT explicitly set
            gateway: Some(GatewaySpec {
                enabled: Some(true),
                // routeType defaults to Http, but for SshBastion it should be Tcp
                ..Default::default()
            }),
            ..Default::default()
        },
        status: None,
    };

    // TCPRoute should be built for SshBastion with gateway enabled,
    // even if routeType is not explicitly set, because SshBastion
    // needs TCP not HTTP.
    let route = servarr_resources::tcproute::build(&app).unwrap();
    assert!(
        route.is_some(),
        "SshBastion with enabled gateway should build TCPRoute (routeType should default to Tcp)"
    );

    // The actual #49 bug: HTTPRoute must NOT be built for SshBastion.
    // SSH is TCP-only, so an HTTPRoute would silently fail to expose it.
    let http_route = servarr_resources::httproute::build(&app).unwrap();
    assert!(
        http_route.is_none(),
        "HTTPRoute must not be built for SshBastion — SSH is TCP only"
    );
}

fn make_bastion(public_keys: &str, rsync_allowed_flags: Option<Vec<String>>) -> ServarrApp {
    ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion".into()),
            namespace: Some("infra".into()),
            uid: Some("uid-bastion-checksum".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![SshUser {
                    name: "alice".into(),
                    uid: 1001,
                    gid: 1001,
                    mode: SshMode::Rsync,
                    restricted_rsync: rsync_allowed_flags.map(|flags| RestrictedRsyncConfig {
                        allowed_paths: flags,
                    }),
                    shell: None,
                    public_keys: public_keys.into(),
                }],
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    }
}

#[test]
fn test_config_checksum_changes_on_bastion_key_rotation() {
    let a = make_bastion("ssh-ed25519 AAAAC3 alice1", None);
    let b = make_bastion("ssh-ed25519 AAAAC3 alice2", None);
    let ca = servarr_resources::deployment::config_checksum(&a);
    let cb = servarr_resources::deployment::config_checksum(&b);
    assert!(
        ca.is_some(),
        "checksum must be present for bastion with keys"
    );
    assert_ne!(ca, cb, "checksum must change when public_keys rotate");
}

#[test]
fn test_config_checksum_changes_on_rsync_flag_change() {
    let a = make_bastion("ssh-ed25519 AAAAC3 alice", Some(vec!["--archive".into()]));
    let b = make_bastion(
        "ssh-ed25519 AAAAC3 alice",
        Some(vec!["--archive".into(), "--compress".into()]),
    );
    let ca = servarr_resources::deployment::config_checksum(&a);
    let cb = servarr_resources::deployment::config_checksum(&b);
    assert_ne!(
        ca, cb,
        "checksum must change when allowed rsync flags change"
    );
}
// ============================================================
// Config Checksum Audit Tests (#160)
// ============================================================

#[test]
fn test_config_checksum_includes_sabnzbd_tar_unpack_configmap() {
    // Test: tar-unpack ConfigMap should trigger checksum changes (used by init container).
    let app_with_tar = ServarrApp {
        metadata: ObjectMeta {
            name: Some("sabnzbd".into()),
            namespace: Some("media".into()),
            uid: Some("uid-checksum-tar".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sabnzbd,
            app_config: Some(AppConfig::Sabnzbd(SabnzbdConfig {
                host_whitelist: vec![],
                tar_unpack: true,
            })),
            ..Default::default()
        },
        status: None,
    };

    let app_no_tar = ServarrApp {
        metadata: ObjectMeta {
            name: Some("sabnzbd".into()),
            namespace: Some("media".into()),
            uid: Some("uid-checksum-no-tar".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sabnzbd,
            app_config: Some(AppConfig::Sabnzbd(SabnzbdConfig {
                host_whitelist: vec![],
                tar_unpack: false,
            })),
            ..Default::default()
        },
        status: None,
    };

    let checksum_with_tar = servarr_resources::deployment::config_checksum(&app_with_tar);
    let checksum_no_tar = servarr_resources::deployment::config_checksum(&app_no_tar);

    // tar_unpack ConfigMap is processed by init container and should trigger a restart.
    assert_ne!(
        checksum_with_tar, checksum_no_tar,
        "checksum must change when tar_unpack toggles"
    );
}

#[test]
fn test_config_checksum_includes_sabnzbd_host_whitelist_configmap() {
    // Test: host-whitelist ConfigMap should trigger checksum changes (processed by init container).
    let app_with_whitelist = ServarrApp {
        metadata: ObjectMeta {
            name: Some("sabnzbd".into()),
            namespace: Some("media".into()),
            uid: Some("uid-checksum-wl".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sabnzbd,
            app_config: Some(AppConfig::Sabnzbd(SabnzbdConfig {
                host_whitelist: vec!["example.com".into()],
                tar_unpack: false,
            })),
            ..Default::default()
        },
        status: None,
    };

    let app_no_whitelist = ServarrApp {
        metadata: ObjectMeta {
            name: Some("sabnzbd".into()),
            namespace: Some("media".into()),
            uid: Some("uid-checksum-no-wl".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::Sabnzbd,
            app_config: Some(AppConfig::Sabnzbd(SabnzbdConfig {
                host_whitelist: vec![],
                tar_unpack: false,
            })),
            ..Default::default()
        },
        status: None,
    };

    let checksum_with_whitelist =
        servarr_resources::deployment::config_checksum(&app_with_whitelist);
    let checksum_no_whitelist = servarr_resources::deployment::config_checksum(&app_no_whitelist);

    // host-whitelist ConfigMap is covered by build(app) and should affect the checksum.
    assert_ne!(
        checksum_with_whitelist, checksum_no_whitelist,
        "checksum must change when host_whitelist changes"
    );
}

// ---------------------------------------------------------------------------
// secret::build_api_key tests
// ---------------------------------------------------------------------------

#[test]
fn test_build_api_key_no_secret_name_returns_none() {
    let app = make_app(AppType::Sonarr); // api_key_secret defaults to None
    let result = servarr_resources::secret::build_api_key(&app, "abc123");
    assert!(result.is_none());
}

#[test]
fn test_build_api_key_with_secret_name_returns_secret() {
    let mut app = make_app(AppType::Sonarr);
    app.spec.api_key_secret = Some("my-sonarr-key".into());
    let result = servarr_resources::secret::build_api_key(&app, "deadbeef");
    let secret = result.expect("expected a Secret");

    assert_eq!(secret.metadata.name.as_deref(), Some("my-sonarr-key"));
    assert_eq!(secret.metadata.namespace.as_deref(), Some("media"));
    assert_eq!(secret.type_.as_deref(), Some("Opaque"));

    let string_data = secret.string_data.expect("string_data must be set");
    assert_eq!(
        string_data.get("api-key").map(String::as_str),
        Some("deadbeef")
    );
}

// ---------------------------------------------------------------------------
// #408: operator_reserved_mounts / build_volume_mounts drift guard
// ---------------------------------------------------------------------------

/// Every `AppType` variant — kept in sync with `AppDefaults::validate_all`'s
/// own list. Scenarios built from this cover the "ordinary app reserves
/// nothing" direction too, not just the four app types with reserved mounts.
const ALL_APP_TYPES: [AppType; 18] = [
    AppType::Sonarr,
    AppType::Radarr,
    AppType::Lidarr,
    AppType::Prowlarr,
    AppType::Sabnzbd,
    AppType::Transmission,
    AppType::Tautulli,
    AppType::Seerr,
    AppType::Maintainerr,
    AppType::Jackett,
    AppType::Jellyfin,
    AppType::Plex,
    AppType::SshBastion,
    AppType::Bazarr,
    AppType::Subgen,
    AppType::Unpackerr,
    AppType::Cleanuparr,
    AppType::Houndarr,
];

/// The exact per-user mount paths `build_volume_mounts` injects for `app`'s
/// SSH bastion users (`/home/<user>/.ssh` for shell mode,
/// `/usr/local/bin/restricted-rsync-<user>` for restricted-rsync mode).
/// Derived from the app spec itself, not a path-substring heuristic, so a
/// future fixed mount that happens to contain "/home/" or "restricted-rsync-"
/// can't be mistaken for one of these and silently excluded from the guard.
fn per_user_mount_paths(app: &ServarrApp) -> std::collections::HashSet<String> {
    match &app.spec.app_config {
        Some(AppConfig::SshBastion(sc)) => sc
            .users
            .iter()
            .flat_map(|u| {
                [
                    format!("/home/{}/.ssh", u.name),
                    format!("/usr/local/bin/restricted-rsync-{}", u.name),
                ]
            })
            .collect(),
        _ => std::collections::HashSet::new(),
    }
}

/// The fixed, non-per-user, non-persistence (mount_path, volume_name) pairs
/// actually injected by `build_volume_mounts` for `app`.
fn actual_fixed_mounts(app: &ServarrApp) -> std::collections::HashSet<(String, String)> {
    let defaults = AppDefaults::try_for_app(&app.spec.app).expect("app defaults");
    let persistence = defaults
        .resolve_persistence(app)
        .expect("resolve persistence");
    let persistence_paths: std::collections::HashSet<String> = persistence
        .volumes
        .iter()
        .map(|v| v.mount_path.clone())
        .chain(persistence.nfs_mounts.iter().map(|m| m.mount_path.clone()))
        .collect();
    let per_user_paths = per_user_mount_paths(app);

    let deploy = build_deployment(app);
    let container = deploy
        .spec
        .unwrap()
        .template
        .spec
        .unwrap()
        .containers
        .into_iter()
        .next()
        .unwrap();
    container
        .volume_mounts
        .unwrap_or_default()
        .into_iter()
        .filter(|m| {
            !persistence_paths.contains(&m.mount_path) && !per_user_paths.contains(&m.mount_path)
        })
        .map(|m| (m.mount_path, m.name))
        .collect()
}

/// The (mount_path, volume_name) pairs `operator_reserved_mounts` declares
/// reserved for `app`.
fn expected_reserved_mounts(app: &ServarrApp) -> std::collections::HashSet<(String, String)> {
    servarr_crds::operator_reserved_mounts(&app.spec)
        .into_iter()
        .map(|(path, name)| (path.to_string(), name.to_string()))
        .collect()
}

/// Guards against #408: `operator_reserved_mounts` (`servarr-crds`) and
/// `build_volume_mounts` (`servarr-resources`) hand-copy the same fixed mount
/// paths with no compile-time link between them — `servarr-resources`
/// depends on `servarr-crds`, not the other way, so `servarr-crds` cannot
/// import `build_volume_mounts` to check itself — so a new mount added to
/// one without the other previously fell out of scope silently. This test
/// fails if the two ever drift, comparing full (path, name) pairs (not just
/// paths) across every `AppType`, not only the ones known today to have
/// reserved mounts.
#[test]
fn test_operator_reserved_mounts_matches_build_volume_mounts() {
    let mut transmission_with_creds = make_app(AppType::Transmission);
    transmission_with_creds.spec.admin_credentials = Some(AdminCredentialsSpec {
        secret_name: "transmission-admin".into(),
    });

    let mut prowlarr_with_defs = make_app(AppType::Prowlarr);
    prowlarr_with_defs.spec.app_config = Some(AppConfig::Prowlarr(ProwlarrConfig {
        custom_definitions: vec![IndexerDefinition {
            name: "my-tracker".into(),
            content: "---".into(),
        }],
    }));

    let mut ssh_bastion_with_keys = make_app(AppType::SshBastion);
    ssh_bastion_with_keys.spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig {
        users: vec![
            SshUser {
                name: "alice".into(),
                uid: 1000,
                gid: 1000,
                mode: SshMode::Shell,
                public_keys: "ssh-ed25519 AAAA".into(),
                ..Default::default()
            },
            SshUser {
                name: "bob".into(),
                uid: 1001,
                gid: 1001,
                mode: SshMode::RestrictedRsync,
                public_keys: "ssh-ed25519 BBBB".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    }));

    let mut scenarios: Vec<ServarrApp> = ALL_APP_TYPES.iter().cloned().map(make_app).collect();
    scenarios.push(transmission_with_creds);
    scenarios.push(prowlarr_with_defs);
    scenarios.push(ssh_bastion_with_keys);

    for app in &scenarios {
        let expected = expected_reserved_mounts(app);
        let actual = actual_fixed_mounts(app);
        assert_eq!(
            actual, expected,
            "operator_reserved_mounts (servarr-crds) drifted from build_volume_mounts's \
             fixed mounts (servarr-resources) for {:?}",
            app.spec.app
        );
    }
}

/// The `ssh-home-<user>` PVC volume name build_volumes injects for a Shell-mode SSH bastion
/// user — parameterized by username, so (like per-user mount paths) it can't be part of a
/// statically-enumerable reserved-name list and must be excluded from the drift-guard
/// comparison the same way `per_user_mount_paths` excludes per-user mount paths above.
fn per_user_volume_names(app: &ServarrApp) -> std::collections::HashSet<String> {
    match &app.spec.app_config {
        Some(AppConfig::SshBastion(sc)) => sc
            .users
            .iter()
            .filter(|u| u.mode == SshMode::Shell)
            .map(|u| format!("ssh-home-{}", u.name))
            .collect(),
        _ => std::collections::HashSet::new(),
    }
}

/// The fixed, non-per-user, non-persistence, non-`nfs-<name>` pod-level volume *names*
/// actually injected by `build_volumes` for `app`.
fn actual_fixed_volume_names(app: &ServarrApp) -> std::collections::HashSet<String> {
    let defaults = AppDefaults::try_for_app(&app.spec.app).expect("app defaults");
    let persistence = defaults
        .resolve_persistence(app)
        .expect("resolve persistence");
    let persistence_names: std::collections::HashSet<String> =
        persistence.volumes.iter().map(|v| v.name.clone()).collect();
    let per_user_names = per_user_volume_names(app);

    let deploy = build_deployment(app);
    let pod_volumes = deploy
        .spec
        .unwrap()
        .template
        .spec
        .unwrap()
        .volumes
        .unwrap_or_default();

    pod_volumes
        .into_iter()
        .map(|v| v.name)
        .filter(|name| {
            !persistence_names.contains(name)
                && !per_user_names.contains(name)
                && !name.starts_with("nfs-")
        })
        .collect()
}

/// The volume names `operator_reserved_mounts` + `operator_reserved_volume_names` declare
/// reserved for `app`, combined — the full reserved-*name* domain `find_volume_name_collision`
/// checks against.
fn expected_reserved_volume_names(app: &ServarrApp) -> std::collections::HashSet<String> {
    servarr_crds::operator_reserved_mounts(&app.spec)
        .into_iter()
        .map(|(_, name)| name.to_string())
        .chain(
            servarr_crds::operator_reserved_volume_names(&app.spec)
                .into_iter()
                .map(str::to_string),
        )
        .collect()
}

/// Guards against a SEC-001 recurrence: `find_volume_name_collision` (servarr-crds) checks a
/// spec's volume names against `operator_reserved_mounts` + `operator_reserved_volume_names`,
/// but the two lists are hand-maintained independently of `build_volumes` (servarr-resources),
/// which actually decides what fixed volume names reach the pod spec. A new fixed volume added
/// to `build_volumes` without a matching reserved-name entry would silently fall outside
/// volume-name collision detection, the same drift risk #408 fixed for mount paths.
#[test]
fn test_operator_reserved_volume_names_matches_build_volumes() {
    let mut sabnzbd_tar_unpack = make_app(AppType::Sabnzbd);
    sabnzbd_tar_unpack.spec.app_config = Some(AppConfig::Sabnzbd(SabnzbdConfig {
        tar_unpack: true,
        ..Default::default()
    }));

    let mut sabnzbd_host_whitelist = make_app(AppType::Sabnzbd);
    sabnzbd_host_whitelist.spec.app_config = Some(AppConfig::Sabnzbd(SabnzbdConfig {
        host_whitelist: vec!["sonarr.example.com".into()],
        ..Default::default()
    }));

    let mut ssh_bastion_with_rsync_user = make_app(AppType::SshBastion);
    ssh_bastion_with_rsync_user.spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig {
        users: vec![SshUser {
            name: "carol".into(),
            uid: 1002,
            gid: 1002,
            mode: SshMode::Rsync,
            public_keys: "ssh-ed25519 CCCC".into(),
            ..Default::default()
        }],
        ..Default::default()
    }));

    let mut scenarios: Vec<ServarrApp> = ALL_APP_TYPES.iter().cloned().map(make_app).collect();
    scenarios.push(sabnzbd_tar_unpack);
    scenarios.push(sabnzbd_host_whitelist);
    scenarios.push(ssh_bastion_with_rsync_user);

    for app in &scenarios {
        let expected = expected_reserved_volume_names(app);
        let actual = actual_fixed_volume_names(app);
        assert_eq!(
            actual, expected,
            "operator_reserved_mounts/operator_reserved_volume_names (servarr-crds) drifted \
             from build_volumes's fixed volume names (servarr-resources) for {:?}",
            app.spec.app
        );
    }
}

/// #606: Kubernetes auto-injects a `<SERVICE_NAME>_PORT` env var (Docker-links
/// compatibility) into every pod in the same namespace, in the form
/// `tcp://<clusterIP>:<port>`. Houndarr's own container reads `HOUNDARR_PORT` for its
/// `--port` CLI flag, so a Service named "houndarr" corrupts its own port value. Disabling
/// `enableServiceLinks` stops Kubernetes from injecting these for every app, not just
/// Houndarr, closing the same landmine for any future app with a colliding env var name.
#[test]
fn test_deployment_disables_service_links_for_every_app_type() {
    for app_type in ALL_APP_TYPES.iter() {
        let app = make_app(app_type.clone());
        let deploy = build_deployment(&app);
        let pod_spec = deploy.spec.unwrap().template.spec.unwrap();
        assert_eq!(
            pod_spec.enable_service_links,
            Some(false),
            "{app_type:?}: enableServiceLinks must be false to avoid Kubernetes' auto-injected \
             <SERVICE>_PORT env vars colliding with app-level env vars of the same name"
        );
    }
}

/// A Seerr app that asks for the ownership migration (#547).
fn migrating_seerr(app: &mut ServarrApp) {
    app.spec.app_config = Some(AppConfig::Seerr(Box::new(servarr_crds::SeerrConfig {
        migrate_config_ownership: true,
        ..Default::default()
    })));
}

#[test]
fn test_deployment_seerr_config_ownership_migration_is_off_by_default() {
    let mut app = make_app(AppType::Seerr);
    assert!(!has_migrate_config_ownership_container(&app));
    app.spec.app_config = Some(AppConfig::Seerr(Box::default()));
    assert!(!has_migrate_config_ownership_container(&app));
}

// ---------------------------------------------------------------------------
// #466: drift guards for independently-maintained lists
// ---------------------------------------------------------------------------

/// The first (main) container of a built deployment.
fn first_container(deploy: &Deployment) -> &k8s_openapi::api::core::v1::Container {
    deploy
        .spec
        .as_ref()
        .and_then(|s| s.template.spec.as_ref())
        .and_then(|s| s.containers.first())
        .expect("deployment must have a main container")
}

/// The pod spec of a built deployment.
fn pod_spec(deploy: &Deployment) -> &k8s_openapi::api::core::v1::PodSpec {
    deploy
        .spec
        .as_ref()
        .and_then(|s| s.template.spec.as_ref())
        .expect("deployment must have a pod spec")
}

/// #466 drift guard: the `AppType` -> API-key env var name match in
/// `deployment::build` hardcodes `SONARR__AUTH__APIKEY` and friends with no
/// compile-time link to the app name. A wrong name silently deploys the app
/// without API key configuration taking effect. This test derives the injected
/// env var from a real build and checks the name for each *arr app, and that a
/// non-*arr app gets none.
#[test]
fn test_api_key_env_var_drift_guard() {
    // The four Servarr v3 apps accept an API key through the ASP.NET Core
    // double-underscore env var override. The expected name is `<APP>__AUTH__APIKEY`.
    let arr_apps = [
        (AppType::Sonarr, "SONARR__AUTH__APIKEY"),
        (AppType::Radarr, "RADARR__AUTH__APIKEY"),
        (AppType::Lidarr, "LIDARR__AUTH__APIKEY"),
        (AppType::Prowlarr, "PROWLARR__AUTH__APIKEY"),
    ];

    for (app_type, expected_env) in arr_apps {
        let mut app = make_app(app_type.clone());
        app.spec.api_key_secret = Some("test-key".into());
        let deploy = build_deployment(&app);
        let env = first_container(&deploy).env.as_ref().unwrap();
        let apikey = env
            .iter()
            .find(|e| e.name.ends_with("__AUTH__APIKEY"))
            .unwrap_or_else(|| {
                panic!("{app_type:?} with api_key_secret must inject an API key env var")
            });
        assert_eq!(
            apikey.name, expected_env,
            "API key env var name drifted for {app_type:?}"
        );
        // The value comes from the referenced Secret, not a literal.
        let secret_ref = apikey
            .value_from
            .as_ref()
            .and_then(|s| s.secret_key_ref.as_ref())
            .expect("API key env var must use a secretKeyRef");
        assert_eq!(secret_ref.name, "test-key");
        assert_eq!(secret_ref.key, "api-key");
    }

    // A non-*arr app gets no API key env var even when api_key_secret is set.
    for app_type in [AppType::Sabnzbd, AppType::Transmission, AppType::Bazarr] {
        let mut app = make_app(app_type.clone());
        app.spec.api_key_secret = Some("test-key".into());
        let deploy = build_deployment(&app);
        let env = first_container(&deploy).env.as_ref().unwrap();
        assert!(
            env.iter().all(|e| !e.name.ends_with("__AUTH__APIKEY")),
            "{app_type:?} must not get an API key env var"
        );
    }
}

/// #466 drift guard: the Bazarr init ConfigMap (`configmap::build_bazarr_init`)
/// and the deployment's Bazarr volume + init container (`deployment::build`)
/// each check `AppType::Bazarr` independently, the same class of duplication as
/// #408. This test derives the ConfigMap side from a real build and
/// cross-checks it against the deployment side for every `AppType`, so the two
/// cannot drift.
#[test]
fn test_bazarr_init_drift_guard() {
    for app_type in &ALL_APP_TYPES {
        let app = make_app(app_type.clone());
        let init_cm = servarr_resources::configmap::build_bazarr_init(&app);
        let deploy = build_deployment(&app);
        let spec = pod_spec(&deploy);

        let has_init_volume = spec
            .volumes
            .as_ref()
            .is_some_and(|v| v.iter().any(|vol| vol.name == "bazarr-init-scripts"));
        let has_init_container = spec
            .init_containers
            .as_ref()
            .is_some_and(|c| c.iter().any(|ic| ic.name == "bazarr-init"));

        if init_cm.is_some() {
            assert!(
                has_init_volume,
                "Bazarr init ConfigMap exists but no bazarr-init-scripts volume for {app_type:?}"
            );
            assert!(
                has_init_container,
                "Bazarr init ConfigMap exists but no bazarr-init init container for {app_type:?}"
            );
        } else {
            assert!(
                !has_init_volume,
                "bazarr-init-scripts volume present without an init ConfigMap for {app_type:?}"
            );
            assert!(
                !has_init_container,
                "bazarr-init init container present without an init ConfigMap for {app_type:?}"
            );
        }
    }
}

/// #466 drift guard: `SSH_MANAGED_ENV` in `deployment::build` lists the env var
/// names the operator protects from user override for the SSH bastion. Adding a
/// new operator-managed SSH setting without updating this list could let an
/// unsafe user override slip through. This test drives a bastion that sets every
/// managed env var, supplies a user env var that tries to override each managed
/// name, and checks that the operator's value wins while an unmanaged name
/// passes through.
#[test]
fn test_ssh_managed_env_drift_guard() {
    // The env var names the operator manages for SSH bastion security. This
    // mirrors `SSH_MANAGED_ENV` in `deployment::build`; if that list grows, this
    // test's override attempt for the new name is not covered until it is added
    // here, which is the point of the guard.
    let managed = [
        "SSH_USERS",
        "SSH_ENABLE_PASSWORD_AUTH",
        "TCP_FORWARDING",
        "GATEWAY_PORTS",
        "SFTP_CHROOT",
    ];

    // A bastion configured to set every managed env var, plus a user env var
    // that tries to override each managed name with a sentinel value.
    let mut app = make_app(AppType::SshBastion);
    app.spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig {
        users: vec![SshUser {
            name: "alice".into(),
            uid: 1000,
            gid: 1000,
            mode: SshMode::Shell,
            public_keys: "ssh-ed25519 AAAA".into(),
            ..Default::default()
        }],
        enable_password_auth: false, // sets SSH_ENABLE_PASSWORD_AUTH=false
        tcp_forwarding: true,        // sets TCP_FORWARDING=true
        gateway_ports: true,         // sets GATEWAY_PORTS=true
        disable_sftp: true,          // sets DISABLE_SFTP=true
        sftp_chroot: "/custom".into(), // sets SFTP_CHROOT=/custom
        motd: "hello".into(),        // sets MOTD (not managed)
    }));
    // User tries to override every managed name. Each must be dropped.
    // SFTP_MODE is protected too, although the operator never sets it.
    app.spec.env = managed
        .iter()
        .chain([&"SFTP_MODE"])
        .map(|name| servarr_crds::EnvVar {
            name: (*name).to_string(),
            value: "user-override".to_string(),
        })
        .collect();

    let deploy = build_deployment(&app);
    let env = first_container(&deploy).env.as_ref().unwrap();
    assert!(env.iter().all(|e| e.name != "SFTP_MODE"), "{env:?}");

    // Each managed name appears exactly once, with the operator's value, never
    // the user's sentinel.
    for name in managed {
        let occurrences: Vec<_> = env.iter().filter(|e| e.name == *name).collect();
        assert_eq!(
            occurrences.len(),
            1,
            "{name} must appear exactly once (user override dropped), got {}",
            occurrences.len()
        );
        assert_ne!(
            occurrences[0].value.as_deref(),
            Some("user-override"),
            "{name} kept the user override instead of the operator value"
        );
    }

    // An unmanaged name passes through untouched.
    app.spec.env.push(servarr_crds::EnvVar {
        name: "CUSTOM_VAR".to_string(),
        value: "user-value".to_string(),
    });
    let deploy = build_deployment(&app);
    let env = first_container(&deploy).env.as_ref().unwrap();
    assert!(
        env.iter()
            .any(|e| e.name == "CUSTOM_VAR" && e.value.as_deref() == Some("user-value")),
        "an unmanaged user env var must pass through"
    );
}

#[test]
fn test_ssh_bastion_keeps_a_user_disable_sftp_entry() {
    let mut app = make_app(AppType::SshBastion);
    app.spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig::default()));
    app.spec.env = vec![servarr_crds::EnvVar {
        name: "DISABLE_SFTP".to_string(),
        value: "true".to_string(),
    }];

    let deploy = build_deployment(&app);

    let env = first_container(&deploy).env.as_ref().unwrap();
    let found = env.iter().find(|e| e.name == "DISABLE_SFTP");
    assert_eq!(found.and_then(|e| e.value.as_deref()), Some("true"));
}

#[test]
fn test_ssh_bastion_disable_sftp_replaces_a_user_entry() {
    let mut app = make_app(AppType::SshBastion);
    app.spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig {
        disable_sftp: true,
        ..Default::default()
    }));
    app.spec.env = vec![servarr_crds::EnvVar {
        name: "DISABLE_SFTP".to_string(),
        value: "false".to_string(),
    }];

    let deploy = build_deployment(&app);

    let env = first_container(&deploy).env.as_ref().unwrap();
    let found: Vec<_> = env
        .iter()
        .filter(|e| e.name == "DISABLE_SFTP")
        .map(|e| e.value.as_deref())
        .collect();
    assert_eq!(found, [Some("true")]);
}

#[test]
fn a_partial_resources_block_takes_the_other_values_from_the_app_defaults() {
    let mut app = make_app(AppType::Sonarr);
    app.spec.resources = Some(ResourceRequirements {
        limits: ResourceList {
            memory: "1Gi".into(),
            cpu: String::new(),
        },
        requests: ResourceList::default(),
    });

    let pod = build_deployment(&app).spec.unwrap().template.spec.unwrap();
    let resources = pod.containers[0].resources.clone().unwrap();

    let defaults = AppDefaults::try_for_app(&AppType::Sonarr)
        .expect("sonarr defaults")
        .resources;
    let limits = resources.limits.unwrap();
    assert_eq!(limits["memory"].0, "1Gi");
    assert_eq!(limits["cpu"].0, defaults.limits.cpu);
    let requests = resources.requests.unwrap();
    assert_eq!(requests["memory"].0, defaults.requests.memory);
    assert_eq!(requests["cpu"].0, defaults.requests.cpu);
}
