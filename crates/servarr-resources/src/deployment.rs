use k8s_openapi::api::apps::v1::{Deployment, DeploymentSpec, DeploymentStrategy};
use k8s_openapi::api::core::v1::{
    Capabilities, ConfigMapVolumeSource, Container, ContainerPort, EmptyDirVolumeSource, EnvVar,
    EnvVarSource, ExecAction, HTTPGetAction, LocalObjectReference, NFSVolumeSource,
    PersistentVolumeClaimVolumeSource, PodSecurityContext, PodSpec, PodTemplateSpec, Probe,
    ResourceRequirements as K8sResources, SeccompProfile, SecretKeySelector, SecurityContext,
    TCPSocketAction, Volume, VolumeMount,
};
use k8s_openapi::apimachinery::pkg::api::resource::Quantity;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{LabelSelector, ObjectMeta};
use k8s_openapi::apimachinery::pkg::util::intstr::IntOrString;
use kube::ResourceExt;
use servarr_crds::*;
use std::collections::{BTreeMap, HashMap};

use crate::common;

mod entry_patch;
use entry_patch::ENTRY_PATCH_SCRIPT;

/// Compute a SHA-256 checksum of any config data that should trigger a pod restart.
pub fn config_checksum(app: &ServarrApp) -> Option<String> {
    use sha2::{Digest, Sha256};

    let config_maps = [
        crate::configmap::build(app),
        crate::configmap::build_prowlarr_definitions(app),
        // ponytail: sub_path mounts are not auto-updated by kubelet; restart required
        crate::configmap::build_ssh_bastion_restricted_rsync(app),
        crate::configmap::build_tar_unpack(app),
    ];

    let mut hasher = Sha256::new();
    let mut has_data = false;

    for cm in config_maps.iter().flatten() {
        if let Some(data) = cm.data.as_ref() {
            let mut keys: Vec<_> = data.keys().collect();
            keys.sort();
            for key in keys {
                hasher.update(key.as_bytes());
                hasher.update(data[key].as_bytes());
            }
            has_data = true;
        }
    }

    // authorized-keys is copied by an init container at startup; key rotation
    // requires a pod restart to take effect.
    if let Some(secret) = crate::secret::build_authorized_keys(app)
        && let Some(data) = secret.string_data.as_ref()
    {
        let mut keys: Vec<_> = data.keys().collect();
        keys.sort();
        for key in keys {
            hasher.update(key.as_bytes());
            hasher.update(data[key].as_bytes());
        }
        has_data = true;
    }

    has_data.then(|| hex::encode(hasher.finalize()))
}

pub fn build(
    app: &ServarrApp,
    image_overrides: &HashMap<String, ImageSpec>,
) -> Result<Deployment, String> {
    let mut defaults = AppDefaults::try_for_app(&app.spec.app)
        .inspect_err(|e| common::log_app_defaults_error(app, e))?;

    // Apply image override from operator config (env vars / Helm values).
    // Merge rather than replace: a partial override (e.g. only the repository
    // from DEFAULT_IMAGE_<APP>_REPO without a matching _TAG) inherits the
    // missing half from the compiled default instead of producing a broken
    // `repo:` reference (#38).
    let app_key = app.spec.app.to_string();
    if let Some(override_image) = image_overrides.get(&app_key) {
        defaults.image = override_image.clone().merge_with(&defaults.image);
    }

    let name = common::app_name(app);
    let ns = common::app_namespace(app);
    let labels = common::labels(app);
    let selector_labels = common::selector_labels(app);

    // CR-level image spec takes highest priority, then env override, then compiled
    // default. A partial CR image (e.g. only `tag`) inherits the missing
    // repository/tag from the default rather than overriding it with "" (#38).
    let image_spec = match app.spec.image.as_ref() {
        Some(user) => user.clone().merge_with(&defaults.image),
        None => defaults.image.clone(),
    };
    let security = app.spec.security.as_ref().unwrap_or(&defaults.security);
    let svc_spec = app.spec.service.as_ref().unwrap_or(&defaults.service);
    let resources = app.spec.resources.as_ref().unwrap_or(&defaults.resources);
    // Always merge the app-type default persistence with the spec so that
    // app-type-specific PVCs (e.g. SshBastion's host-keys) are preserved even
    // when a MediaStack injects NFS mounts via stack defaults.
    let persistence = defaults
        .resolve_persistence(app)
        .inspect_err(|e| common::log_app_defaults_error(app, e))?;
    // Field-merge probes so partial overrides inherit missing fields from defaults (#59).
    // ProbeSpec::merge_with treats `self` as the user override (it wins per field),
    // so the user spec must be the receiver and the app default the argument.
    let merged_probes: ProbeSpec;
    let probes = match &app.spec.probes {
        None => &defaults.probes,
        Some(spec) => {
            merged_probes = spec.clone().merge_with(&defaults.probes);
            &merged_probes
        }
    };
    let uid = app.spec.uid.unwrap_or(defaults.uid);
    let gid = app.spec.gid.unwrap_or(defaults.gid);

    let image = if !image_spec.digest.is_empty() {
        format!("{}@{}", image_spec.repository, image_spec.digest)
    } else {
        format!("{}:{}", image_spec.repository, image_spec.tag)
    };

    let container_ports = build_container_ports(svc_spec, app);
    let has_host_port = container_ports.iter().any(|p| p.host_port.is_some());
    let volume_mounts = build_volume_mounts(&persistence, app);
    let volumes = build_volumes(app, &persistence);
    let env_vars = build_env_vars(app, &defaults, uid, gid, &persistence);
    let (container_security, pod_security) =
        build_security_contexts(security, app, &defaults, uid, gid);

    // Auto-select exec probes for Transmission with auth enabled
    let effective_probes = maybe_override_probes_for_auth(app, probes);
    let liveness = build_probe(&effective_probes.liveness, svc_spec);
    let readiness = build_probe(&effective_probes.readiness, svc_spec);
    let startup = build_startup_probe(&effective_probes.liveness, svc_spec);

    let mut limits = BTreeMap::from([
        ("cpu".into(), Quantity(resources.limits.cpu.clone())),
        ("memory".into(), Quantity(resources.limits.memory.clone())),
    ]);
    let mut requests = BTreeMap::from([
        ("cpu".into(), Quantity(resources.requests.cpu.clone())),
        ("memory".into(), Quantity(resources.requests.memory.clone())),
    ]);

    // Merge GPU device plugin resources (limits == requests required by device plugins)
    if let Some(ref gpu) = app.spec.gpu {
        if let Some(n) = gpu.nvidia.filter(|&n| n > 0) {
            let q = Quantity(n.to_string());
            limits.insert("nvidia.com/gpu".into(), q.clone());
            requests.insert("nvidia.com/gpu".into(), q);
        }
        if let Some(n) = gpu.intel.filter(|&n| n > 0) {
            let q = Quantity(n.to_string());
            limits.insert("gpu.intel.com/i915".into(), q.clone());
            requests.insert("gpu.intel.com/i915".into(), q);
        }
        if let Some(n) = gpu.amd.filter(|&n| n > 0) {
            let q = Quantity(n.to_string());
            limits.insert("amd.com/gpu".into(), q.clone());
            requests.insert("amd.com/gpu".into(), q);
        }
    }

    let k8s_resources = K8sResources {
        limits: Some(limits),
        requests: Some(requests),
        ..Default::default()
    };

    let mut init_containers = build_init_containers(app, &image, &container_security, uid, gid);
    if matches!(app.spec.app, AppType::SshBastion) {
        build_ssh_bastion_init_containers(&mut init_containers, app, &image, &container_security);
    }

    // SshBastion: override the image CMD to tell sshd which port to listen on.
    // panubo/sshd defaults to port 22 but operators configure port 2222 via
    // the service spec.  Passing -p avoids mutating sshd_config inside the
    // container, which would only take effect in that container's overlay layer.
    let ssh_bastion_args: Option<Vec<String>> = if matches!(app.spec.app, AppType::SshBastion) {
        let ssh_port = svc_spec.ports.first().map_or(22, |p| p.port);
        Some(vec![
            "/usr/sbin/sshd".into(),
            "-D".into(),
            "-e".into(),
            "-f".into(),
            "/etc/ssh/sshd_config".into(),
            "-p".into(),
            ssh_port.to_string(),
        ])
    } else {
        None
    };

    let container = Container {
        name: app.spec.app.to_string(),
        image: Some(image.clone()),
        image_pull_policy: Some(image_spec.pull_policy.clone()),
        args: ssh_bastion_args,
        ports: Some(container_ports),
        env: Some(env_vars),
        volume_mounts: Some(volume_mounts),
        resources: Some(k8s_resources),
        security_context: Some(container_security),
        liveness_probe: Some(liveness),
        readiness_probe: Some(readiness),
        startup_probe: Some(startup),
        ..Default::default()
    };

    let containers = vec![container];

    let mut pod_spec = PodSpec {
        automount_service_account_token: Some(false),
        // #606: Kubernetes auto-injects a `<SERVICE_NAME>_PORT` env var (legacy
        // Docker-links compatibility) as `tcp://<clusterIP>:<port>` for every Service
        // in the namespace. Houndarr's own container reads `HOUNDARR_PORT` for its
        // `--port` CLI flag, so its own Service name collided with and corrupted it.
        enable_service_links: Some(false),
        security_context: Some(pod_security),
        containers,
        volumes: Some(volumes),
        ..Default::default()
    };

    if !init_containers.is_empty() {
        pod_spec.init_containers = Some(init_containers);
    }

    if let Some(ref secrets) = app.spec.image_pull_secrets {
        pod_spec.image_pull_secrets = Some(
            secrets
                .iter()
                .map(|s| LocalObjectReference { name: s.clone() })
                .collect(),
        );
    }

    // Merge user-provided nodeSelector with GPU NFD selectors.
    // GPU selectors match the semantic labels produced by the NodeFeatureRule CRs
    // (gpu.intel.com/i915, gpu.nvidia.com/present, gpu.amd.com/present).
    // nodeSelector uses AND semantics: all entries must match on the same node.
    // This is intentional — requesting multiple GPU types is unusual and would
    // require a node that has all of them loaded simultaneously.
    let mut node_selector: std::collections::BTreeMap<String, String> = app
        .spec
        .scheduling
        .as_ref()
        .map(|s| s.node_selector.clone())
        .unwrap_or_default();

    if let Some(ref gpu) = app.spec.gpu {
        if gpu.intel.filter(|&n| n > 0).is_some() {
            node_selector
                .entry("gpu.intel.com/i915".into())
                .or_insert("true".into());
        }
        if gpu.nvidia.filter(|&n| n > 0).is_some() {
            node_selector
                .entry("gpu.nvidia.com/present".into())
                .or_insert("true".into());
        }
        if gpu.amd.filter(|&n| n > 0).is_some() {
            node_selector
                .entry("gpu.amd.com/present".into())
                .or_insert("true".into());
        }
    }

    if !node_selector.is_empty() {
        pod_spec.node_selector = Some(node_selector);
    }

    let strategy = if has_host_port {
        Some(DeploymentStrategy {
            type_: Some("Recreate".to_string()),
            ..Default::default()
        })
    } else {
        None
    };

    Ok(Deployment {
        metadata: ObjectMeta {
            name: Some(name),
            namespace: Some(ns),
            labels: Some(labels.clone()),
            owner_references: Some(vec![common::owner_reference(app)]),
            ..Default::default()
        },
        spec: Some(DeploymentSpec {
            replicas: Some(1),
            strategy,
            selector: LabelSelector {
                match_labels: Some(selector_labels.clone()),
                ..Default::default()
            },
            template: PodTemplateSpec {
                metadata: Some({
                    let mut pod_meta = ObjectMeta {
                        labels: Some(selector_labels),
                        ..Default::default()
                    };
                    let mut annotations = BTreeMap::new();
                    if let Some(checksum) = config_checksum(app) {
                        annotations.insert("servarr.dev/config-checksum".to_string(), checksum);
                    }
                    // Exclude NFS volumes from Velero fs-backup
                    let nfs_volume_names: Vec<String> = persistence
                        .nfs_mounts
                        .iter()
                        .map(|nfs| format!("nfs-{}", nfs.name))
                        .collect();
                    if !nfs_volume_names.is_empty() {
                        annotations.insert(
                            "backup.velero.io/backup-volumes-excludes".to_string(),
                            nfs_volume_names.join(","),
                        );
                    }
                    if let Some(ref user_annotations) = app.spec.pod_annotations {
                        for (k, v) in user_annotations {
                            if annotations.contains_key(k) {
                                tracing::debug!(
                                    annotation = %k,
                                    "skipping user pod annotation that conflicts with operator-managed key"
                                );
                            } else {
                                annotations.insert(k.clone(), v.clone());
                            }
                        }
                    }
                    if !annotations.is_empty() {
                        pod_meta.annotations = Some(annotations);
                    }
                    pod_meta
                }),
                spec: Some(pod_spec),
            },
            ..Default::default()
        }),
        ..Default::default()
    })
}

fn build_container_ports(svc_spec: &ServiceSpec, app: &ServarrApp) -> Vec<ContainerPort> {
    let mut ports: Vec<ContainerPort> = svc_spec
        .ports
        .iter()
        .map(|p| ContainerPort {
            name: Some(p.name.clone()),
            container_port: p.container_port.unwrap_or(p.port),
            protocol: Some(p.protocol.clone()),
            host_port: p.host_port,
            ..Default::default()
        })
        .collect();

    // Transmission peer port
    if let Some(AppConfig::Transmission(ref tc)) = app.spec.app_config
        && let Some(ref peer) = tc.peer_port
    {
        ports.push(ContainerPort {
            name: Some("peer-tcp".into()),
            container_port: peer.port,
            protocol: Some("TCP".into()),
            host_port: if peer.host_port {
                Some(peer.port)
            } else {
                None
            },
            ..Default::default()
        });
        ports.push(ContainerPort {
            name: Some("peer-udp".into()),
            container_port: peer.port,
            protocol: Some("UDP".into()),
            host_port: if peer.host_port {
                Some(peer.port)
            } else {
                None
            },
            ..Default::default()
        });
    }

    ports
}

fn build_volume_mounts(persistence: &PersistenceSpec, app: &ServarrApp) -> Vec<VolumeMount> {
    let mut mounts: Vec<VolumeMount> = persistence
        .volumes
        .iter()
        .map(|v| VolumeMount {
            name: v.name.clone(),
            mount_path: v.mount_path.clone(),
            ..Default::default()
        })
        .collect();

    for nfs in &persistence.nfs_mounts {
        mounts.push(VolumeMount {
            name: format!("nfs-{}", nfs.name),
            mount_path: nfs.mount_path.clone(),
            read_only: nfs.read_only.then_some(true),
            ..Default::default()
        });
    }

    // Transmission watch dir + scripts volume
    if matches!(app.spec.app, AppType::Transmission) {
        mounts.push(VolumeMount {
            name: "watch".into(),
            mount_path: "/watch".into(),
            ..Default::default()
        });
        if app.spec.admin_credentials.is_some() {
            // Admin credentials secret mounted so apply-settings.sh (init container)
            // and 99-transmission-auth.sh (custom-cont-init.d) can read them.
            mounts.push(VolumeMount {
                name: "admin-credentials".into(),
                mount_path: "/run/secrets/admin".into(),
                read_only: Some(true),
                ..Default::default()
            });
            // Mount the auth script into LSIO's custom-cont-init.d so it runs
            // AFTER init-transmission-config (confirmed by s6-rc dependency chain:
            // init-transmission-config → init-config-end → ... → init-custom-files).
            mounts.push(VolumeMount {
                name: "scripts".into(),
                mount_path: "/custom-cont-init.d/99-transmission-auth.sh".into(),
                sub_path: Some("99-transmission-auth.sh".into()),
                read_only: Some(true),
                ..Default::default()
            });
        }
    }

    // Prowlarr custom indexer definitions
    if app
        .spec
        .app_config
        .as_ref()
        .is_some_and(|c| matches!(c, AppConfig::Prowlarr(pc) if !pc.custom_definitions.is_empty()))
    {
        mounts.push(VolumeMount {
            name: "prowlarr-definitions".into(),
            mount_path: "/config/Definitions/Custom".into(),
            read_only: Some(true),
            ..Default::default()
        });
    }

    // SSH bastion: mount the authorized-keys Secret at a staging path.
    // Copy to emptyDir with proper permissions in the copy-authorized-keys init container.
    if let Some(AppConfig::SshBastion(ref sc)) = app.spec.app_config {
        if sc.users.iter().any(|u| !u.public_keys.is_empty()) {
            mounts.push(VolumeMount {
                name: "authorized-keys-src".into(),
                mount_path: "/etc/authorized_keys.src".into(),
                read_only: Some(true),
                ..Default::default()
            });
            mounts.push(VolumeMount {
                name: "authorized-keys".into(),
                mount_path: "/etc/authorized_keys".into(),
                ..Default::default()
            });
        }
        for user in &sc.users {
            if user.mode == SshMode::RestrictedRsync || user.mode == SshMode::Rsync {
                mounts.push(VolumeMount {
                    name: "restricted-rsync".into(),
                    mount_path: format!("/usr/local/bin/restricted-rsync-{}", user.name),
                    sub_path: Some(format!("restricted-rsync-{}.sh", user.name)),
                    read_only: Some(true),
                    ..Default::default()
                });
            }
            // Shell mode: per-user ~/.ssh PVC for persistent SSH client state
            if user.mode == SshMode::Shell {
                mounts.push(VolumeMount {
                    name: format!("ssh-home-{}", user.name),
                    mount_path: format!("/home/{}/.ssh", user.name),
                    ..Default::default()
                });
            }
        }
    }

    mounts
}

fn build_volumes(app: &ServarrApp, persistence: &PersistenceSpec) -> Vec<Volume> {
    let mut volumes: Vec<Volume> = persistence
        .volumes
        .iter()
        .map(|v| Volume {
            name: v.name.clone(),
            persistent_volume_claim: Some(PersistentVolumeClaimVolumeSource {
                claim_name: v
                    .existing_claim_name
                    .clone()
                    .unwrap_or_else(|| common::child_name(app, &v.name)),
                read_only: None,
            }),
            ..Default::default()
        })
        .collect();

    for nfs in &persistence.nfs_mounts {
        volumes.push(Volume {
            name: format!("nfs-{}", nfs.name),
            nfs: Some(NFSVolumeSource {
                server: nfs.server.clone(),
                path: nfs.path.clone(),
                read_only: nfs.read_only.then_some(true),
            }),
            ..Default::default()
        });
    }

    // Transmission ConfigMap + watch dir
    if matches!(app.spec.app, AppType::Transmission) {
        volumes.push(Volume {
            name: "scripts".into(),
            config_map: Some(ConfigMapVolumeSource {
                name: common::app_name(app),
                default_mode: Some(0o755),
                items: Some(vec![
                    k8s_openapi::api::core::v1::KeyToPath {
                        key: "apply-settings.sh".into(),
                        path: "apply-settings.sh".into(),
                        mode: None,
                    },
                    k8s_openapi::api::core::v1::KeyToPath {
                        key: "settings-override.json".into(),
                        path: "settings-override.json".into(),
                        mode: None,
                    },
                    k8s_openapi::api::core::v1::KeyToPath {
                        key: "99-transmission-auth.sh".into(),
                        path: "99-transmission-auth.sh".into(),
                        mode: None,
                    },
                ]),
                ..Default::default()
            }),
            ..Default::default()
        });
        volumes.push(Volume {
            name: "watch".into(),
            empty_dir: Some(Default::default()),
            ..Default::default()
        });
        // Admin credentials volume for the FILE__USER / FILE__PASS mechanism. The username
        // comes from the user's Secret. The `password` file holds the operator-derived salted
        // hash, so the plaintext password never reaches settings.json (#848).
        if let Some(ref ac) = app.spec.admin_credentials {
            use k8s_openapi::api::core::v1::{
                KeyToPath, ProjectedVolumeSource, SecretProjection, VolumeProjection,
            };
            let project = |secret_name: String, key: &str| VolumeProjection {
                secret: Some(SecretProjection {
                    name: secret_name,
                    items: Some(vec![KeyToPath {
                        key: key.into(),
                        path: key.into(),
                        ..Default::default()
                    }]),
                    ..Default::default()
                }),
                ..Default::default()
            };
            volumes.push(Volume {
                name: "admin-credentials".into(),
                projected: Some(ProjectedVolumeSource {
                    sources: Some(vec![
                        project(ac.secret_name.clone(), "username"),
                        project(
                            common::child_name(app, common::RPC_PASSWORD_SECRET_SUFFIX),
                            "password",
                        ),
                    ]),
                    ..Default::default()
                }),
                ..Default::default()
            });
        }
    }

    // Bazarr init scripts ConfigMap and api-key Secret volumes
    if matches!(app.spec.app, AppType::Bazarr) {
        use k8s_openapi::api::core::v1::SecretVolumeSource;
        volumes.push(Volume {
            name: "bazarr-init-scripts".into(),
            config_map: Some(ConfigMapVolumeSource {
                name: common::child_name(app, "init"),
                default_mode: Some(0o755),
                ..Default::default()
            }),
            ..Default::default()
        });
        volumes.push(Volume {
            name: "bazarr-api-key".into(),
            secret: Some(SecretVolumeSource {
                secret_name: Some(common::child_name(app, "api-key")),
                ..Default::default()
            }),
            ..Default::default()
        });
    }

    // Unpackerr init script ConfigMap volume
    if matches!(app.spec.app, AppType::Unpackerr) {
        volumes.push(Volume {
            name: "unpackerr-init-scripts".into(),
            config_map: Some(ConfigMapVolumeSource {
                name: common::child_name(app, "init"),
                default_mode: Some(0o755),
                ..Default::default()
            }),
            ..Default::default()
        });
    }

    // SABnzbd tar-unpack scripts ConfigMap
    if let Some(AppConfig::Sabnzbd(ref sc)) = app.spec.app_config
        && sc.tar_unpack
    {
        volumes.push(Volume {
            name: "tar-unpack-scripts".into(),
            config_map: Some(ConfigMapVolumeSource {
                name: common::child_name(app, "tar-unpack"),
                default_mode: Some(0o755),
                ..Default::default()
            }),
            ..Default::default()
        });
    }

    // SABnzbd ConfigMap for host_whitelist
    if matches!(app.spec.app, AppType::Sabnzbd)
        && app
            .spec
            .app_config
            .as_ref()
            .is_some_and(|c| matches!(c, AppConfig::Sabnzbd(sc) if !sc.host_whitelist.is_empty()))
    {
        volumes.push(Volume {
            name: "sabnzbd-scripts".into(),
            config_map: Some(ConfigMapVolumeSource {
                name: common::child_name(app, "sabnzbd-config"),
                default_mode: Some(0o755),
                ..Default::default()
            }),
            ..Default::default()
        });
    }

    // Prowlarr custom indexer definitions ConfigMap
    if app
        .spec
        .app_config
        .as_ref()
        .is_some_and(|c| matches!(c, AppConfig::Prowlarr(pc) if !pc.custom_definitions.is_empty()))
    {
        volumes.push(Volume {
            name: "prowlarr-definitions".into(),
            config_map: Some(ConfigMapVolumeSource {
                name: common::child_name(app, "prowlarr-definitions"),
                ..Default::default()
            }),
            ..Default::default()
        });
    }

    // SSH bastion: mount the authorized-keys Secret at staging path, then copy to emptyDir
    // with proper permissions to satisfy sshd StrictModes.
    if let Some(AppConfig::SshBastion(ref sc)) = app.spec.app_config {
        use k8s_openapi::api::core::v1::SecretVolumeSource;
        let secret_name = common::child_name(app, "authorized-keys");
        if sc.users.iter().any(|u| !u.public_keys.is_empty()) {
            volumes.push(Volume {
                name: "authorized-keys-src".into(),
                secret: Some(SecretVolumeSource {
                    secret_name: Some(secret_name.clone()),
                    default_mode: Some(0o444),
                    ..Default::default()
                }),
                ..Default::default()
            });
            volumes.push(Volume {
                name: "authorized-keys".into(),
                empty_dir: Some(EmptyDirVolumeSource::default()),
                ..Default::default()
            });
        }
        if sc
            .users
            .iter()
            .any(|u| u.mode == SshMode::RestrictedRsync || u.mode == SshMode::Rsync)
        {
            volumes.push(Volume {
                name: "restricted-rsync".into(),
                config_map: Some(ConfigMapVolumeSource {
                    name: common::child_name(app, "restricted-rsync"),
                    default_mode: Some(0o755),
                    ..Default::default()
                }),
                ..Default::default()
            });
        }
        // Shell mode: per-user ~/.ssh PVC volumes
        for user in &sc.users {
            if user.mode == SshMode::Shell {
                volumes.push(Volume {
                    name: format!("ssh-home-{}", user.name),
                    persistent_volume_claim: Some(PersistentVolumeClaimVolumeSource {
                        claim_name: common::child_name(app, &format!("ssh-home-{}", user.name)),
                        read_only: None,
                    }),
                    ..Default::default()
                });
            }
        }
    }

    volumes
}

fn build_env_vars(
    app: &ServarrApp,
    defaults: &AppDefaults,
    uid: i64,
    gid: i64,
    persistence: &PersistenceSpec,
) -> Vec<EnvVar> {
    let mut env = Vec::new();

    // LinuxServer PUID/PGID
    if matches!(
        app.spec
            .security
            .as_ref()
            .unwrap_or(&defaults.security)
            .profile_type,
        SecurityProfileType::LinuxServer
    ) {
        env.push(EnvVar {
            name: "PUID".into(),
            value: Some(uid.to_string()),
            ..Default::default()
        });
        env.push(EnvVar {
            name: "PGID".into(),
            value: Some(gid.to_string()),
            ..Default::default()
        });
    }

    // Default env from app defaults
    for e in &defaults.env {
        env.push(EnvVar {
            name: e.name.clone(),
            value: Some(e.value.clone()),
            ..Default::default()
        });
    }

    // Placed before the user env loop so spec.env can override DATA_DIR if needed.
    if matches!(app.spec.app, AppType::Maintainerr) {
        let config_vol = persistence.volumes.iter().find(|v| v.name == "config");
        if config_vol.is_none() && !persistence.volumes.is_empty() {
            tracing::warn!(
                app = %app.spec.app,
                "no persistence volume named 'config' found; \
                 defaulting DATA_DIR=/opt/data — set DATA_DIR via spec.env to override"
            );
        }
        let data_dir = config_vol.map_or("/opt/data", |v| v.mount_path.as_str());
        env.retain(|e| e.name != "DATA_DIR");
        env.push(EnvVar {
            name: "DATA_DIR".into(),
            value: Some(data_dir.to_string()),
            ..Default::default()
        });
    }

    // Env var names managed by the operator for SSH bastion security.
    // User-specified env vars must not override these.
    const SSH_MANAGED_ENV: &[&str] = &[
        "SSH_USERS",
        "SSH_ENABLE_PASSWORD_AUTH",
        "TCP_FORWARDING",
        "GATEWAY_PORTS",
        "SFTP_MODE",
        "SFTP_CHROOT",
    ];

    // User-specified env vars (override defaults, but not operator-managed keys)
    for e in &app.spec.env {
        if matches!(app.spec.app, AppType::SshBastion) && SSH_MANAGED_ENV.contains(&e.name.as_str())
        {
            tracing::warn!(
                env = %e.name,
                app = %app.spec.app,
                "ignoring user env var that conflicts with operator-managed SSH setting"
            );
            continue;
        }
        // Remove any default with same name
        env.retain(|existing| existing.name != e.name);
        env.push(EnvVar {
            name: e.name.clone(),
            value: Some(e.value.clone()),
            ..Default::default()
        });
    }

    // SSH bastion env vars
    if let Some(AppConfig::SshBastion(ref sc)) = app.spec.app_config {
        // SSH_USERS: user1:uid1:gid1:shell,user2:uid2:gid2:shell
        let ssh_users: Vec<String> = sc
            .users
            .iter()
            .map(|u| {
                let shell = u.shell.clone().unwrap_or_else(|| {
                    if u.mode == SshMode::RestrictedRsync || u.mode == SshMode::Rsync {
                        format!("/usr/local/bin/restricted-rsync-{}", u.name)
                    } else {
                        "/bin/sh".to_string()
                    }
                });
                format!("{}:{}:{}:{}", u.name, u.uid, u.gid, shell)
            })
            .collect();
        env.push(EnvVar {
            name: "SSH_USERS".into(),
            value: Some(ssh_users.join(",")),
            ..Default::default()
        });

        if !sc.enable_password_auth {
            env.push(EnvVar {
                name: "SSH_ENABLE_PASSWORD_AUTH".into(),
                value: Some("false".into()),
                ..Default::default()
            });
        }
        if sc.tcp_forwarding {
            env.push(EnvVar {
                name: "TCP_FORWARDING".into(),
                value: Some("true".into()),
                ..Default::default()
            });
        }
        if sc.gateway_ports {
            env.push(EnvVar {
                name: "GATEWAY_PORTS".into(),
                value: Some("true".into()),
                ..Default::default()
            });
        }
        if sc.disable_sftp {
            env.push(EnvVar {
                name: "SFTP_MODE".into(),
                value: Some("false".into()),
                ..Default::default()
            });
        }
        if sc.sftp_chroot != "%h" {
            env.push(EnvVar {
                name: "SFTP_CHROOT".into(),
                value: Some(sc.sftp_chroot.clone()),
                ..Default::default()
            });
        }
        if !sc.motd.is_empty() {
            env.push(EnvVar {
                name: "MOTD".into(),
                value: Some(sc.motd.clone()),
                ..Default::default()
            });
        }
    }

    // .NET *arr app API key from Secret.
    // Sonarr, Radarr, Lidarr, and Prowlarr all support setting their API key
    // via the double-underscore ASP.NET Core env var override pattern.  When
    // apiKeySecret is set the operator creates the Secret (if absent) and
    // injects the value here so the app uses the operator-managed key from
    // the moment it first starts.
    if let Some(ref secret_name) = app.spec.api_key_secret {
        let apikey_env = match app.spec.app {
            AppType::Sonarr => Some("SONARR__AUTH__APIKEY"),
            AppType::Radarr => Some("RADARR__AUTH__APIKEY"),
            AppType::Lidarr => Some("LIDARR__AUTH__APIKEY"),
            AppType::Prowlarr => Some("PROWLARR__AUTH__APIKEY"),
            _ => None,
        };
        if let Some(env_name) = apikey_env {
            env.push(EnvVar {
                name: env_name.into(),
                value_from: Some(EnvVarSource {
                    secret_key_ref: Some(SecretKeySelector {
                        name: secret_name.clone(),
                        key: "api-key".into(),
                        optional: Some(false),
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            });
        }
    }

    if let Some(ref ac) = app.spec.admin_credentials {
        // Transmission: enable RPC authentication via the LSIO FILE__ mechanism.
        //
        // LSIO's init-transmission-config runs with `with-contenv bash`, reading
        // from /run/s6/container_environment/. Kubernetes secretKeyRef env vars
        // reach the container process env but do NOT reliably appear in the s6
        // container env store because the built-in USER variable is overwritten
        // by the login system during s6 init.
        //
        // FILE__USER / FILE__PASS tell LSIO's init-envfile script to read the
        // secret files and write their contents into /run/s6/container_environment/
        // as USER and PASS, overriding whatever was there. init-transmission-config
        // (which runs after init-envfile) then sees the correct credentials and
        // sets rpc-authentication-required = true in settings.json.
        //
        // The USER/PASS secretKeyRef vars are kept for exec probe compatibility
        // (curl -sf -u "$USER:$PASS"). The volume is added in build_volumes.
        if matches!(app.spec.app, AppType::Transmission) {
            env.push(EnvVar {
                name: "FILE__USER".into(),
                value: Some("/run/secrets/admin/username".into()),
                ..Default::default()
            });
            env.push(EnvVar {
                name: "FILE__PASS".into(),
                value: Some("/run/secrets/admin/password".into()),
                ..Default::default()
            });
            env.push(EnvVar {
                name: "USER".into(),
                value_from: Some(EnvVarSource {
                    secret_key_ref: Some(SecretKeySelector {
                        name: ac.secret_name.clone(),
                        key: "username".into(),
                        optional: Some(false),
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            });
            env.push(EnvVar {
                name: "PASS".into(),
                value_from: Some(EnvVarSource {
                    secret_key_ref: Some(SecretKeySelector {
                        name: ac.secret_name.clone(),
                        key: "password".into(),
                        optional: Some(false),
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            });
        }
    }

    // Legacy Transmission auth from appConfig.transmission.auth.
    // Deprecated since v1.3: when adminCredentials is also set, this block is skipped to
    // avoid duplicate USER/PASS env vars (SSA rejects the apply with a 500). Emit a
    // deprecation warning so the user knows to remove the legacy block (#542).
    //
    // Gated on the same `AppType::Transmission` predicate as the adminCredentials block
    // above (not just the AppConfig variant): a CR whose `spec.app` and `spec.app_config`
    // disagree is normally rejected by the validating webhook, but when the webhook is off
    // this keeps both blocks making the same app-type decision, so neither one can end up
    // skipped while the other never fires — which would silently drop both USER and PASS.
    if matches!(app.spec.app, AppType::Transmission)
        && let Some(AppConfig::Transmission(ref tc)) = app.spec.app_config
        && let Some(ref auth) = tc.auth
    {
        if app.spec.admin_credentials.is_some() {
            tracing::warn!(
                app = %app.name_any(),
                "appConfig.transmission.auth is deprecated since v1.3; spec.adminCredentials \
                 takes precedence — skipping legacy auth block (adminCredentials already \
                 provides USER/PASS)"
            );
        } else {
            env.push(EnvVar {
                name: "USER".into(),
                value_from: Some(EnvVarSource {
                    secret_key_ref: Some(SecretKeySelector {
                        name: auth.secret_name.clone(),
                        key: "USER".into(),
                        optional: Some(false),
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            });
            env.push(EnvVar {
                name: "PASS".into(),
                value_from: Some(EnvVarSource {
                    secret_key_ref: Some(SecretKeySelector {
                        name: auth.secret_name.clone(),
                        key: "PASS".into(),
                        optional: Some(false),
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            });
        }
    }

    env
}

fn build_security_contexts(
    profile: &SecurityProfile,
    app: &ServarrApp,
    defaults: &AppDefaults,
    _uid: i64,
    gid: i64,
) -> (SecurityContext, PodSecurityContext) {
    match profile.profile_type {
        SecurityProfileType::LinuxServer => (
            SecurityContext {
                allow_privilege_escalation: Some(false),
                read_only_root_filesystem: Some(false),
                run_as_non_root: Some(false),
                capabilities: Some(Capabilities {
                    drop: Some(vec!["ALL".into()]),
                    add: Some(vec![
                        "CHOWN".into(),
                        "FOWNER".into(),
                        "SETGID".into(),
                        "SETUID".into(),
                    ]),
                }),
                ..Default::default()
            },
            PodSecurityContext {
                fs_group: Some(gid),
                seccomp_profile: Some(SeccompProfile {
                    type_: "RuntimeDefault".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        ),
        SecurityProfileType::NonRoot => (
            SecurityContext {
                allow_privilege_escalation: Some(false),
                read_only_root_filesystem: Some(false),
                run_as_non_root: Some(true),
                run_as_user: Some(profile.user),
                run_as_group: Some(profile.group),
                capabilities: Some(Capabilities {
                    drop: Some(vec!["ALL".into()]),
                    ..Default::default()
                }),
                ..Default::default()
            },
            PodSecurityContext {
                fs_group: Some(profile.group),
                seccomp_profile: Some(SeccompProfile {
                    type_: "RuntimeDefault".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        ),
        SecurityProfileType::Custom => {
            let run_as_non_root = profile.run_as_non_root.unwrap_or(true);
            let read_only_root = profile.read_only_root_filesystem.unwrap_or(false);
            let allow_priv_esc = profile.allow_privilege_escalation.unwrap_or(false);
            // Always set runAsUser/runAsGroup explicitly for Custom profiles.
            // The default uid (65534/nobody) is safe; if a user explicitly sets 0
            // they get root, which is an intentional (if inadvisable) choice.
            let run_as_user = Some(profile.user);
            let run_as_group = Some(profile.group);
            if profile.user == 0 {
                // Only warn if root is a deviation from the app's defaults.
                // Apps like SshBastion intentionally run as root (bind :22, SYS_CHROOT, etc.)
                // — silent for them, loud for everything else.
                if defaults.security.user != 0 {
                    tracing::warn!(
                        app = %app.name_any(),
                        "Custom security profile runs as root (user=0); this may be intentional for \
                         the app type but unexpected for others"
                    );
                }
            }
            let caps_drop = if profile.capabilities_drop.is_empty() {
                Some(vec!["ALL".into()])
            } else {
                Some(profile.capabilities_drop.clone())
            };
            (
                SecurityContext {
                    allow_privilege_escalation: Some(allow_priv_esc),
                    read_only_root_filesystem: Some(read_only_root),
                    run_as_non_root: Some(run_as_non_root),
                    run_as_user,
                    run_as_group,
                    capabilities: Some(Capabilities {
                        drop: caps_drop,
                        add: if profile.capabilities_add.is_empty() {
                            None
                        } else {
                            Some(profile.capabilities_add.clone())
                        },
                    }),
                    ..Default::default()
                },
                PodSecurityContext {
                    fs_group: run_as_group,
                    seccomp_profile: Some(SeccompProfile {
                        type_: "RuntimeDefault".into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )
        }
    }
}

/// Map a shell binary path to its Alpine apk package name.
/// Returns `None` for the default `/bin/sh` (already present in Alpine) and for
/// unknown paths (let the user handle those manually).
fn shell_to_apk_package(shell: Option<&str>) -> Option<&'static str> {
    match shell {
        Some("/bin/bash") | Some("/usr/bin/bash") => Some("bash"),
        Some("/bin/zsh") | Some("/usr/bin/zsh") => Some("zsh"),
        Some("/bin/fish") | Some("/usr/bin/fish") | Some("/usr/local/bin/fish") => Some("fish"),
        _ => None,
    }
}

fn build_probe(config: &ProbeConfig, svc_spec: &ServiceSpec) -> Probe {
    let first_port = svc_spec
        .ports
        .first()
        .map(|p| p.name.clone())
        .unwrap_or_else(|| "http".into());

    let mut probe = Probe {
        initial_delay_seconds: Some(config.initial_delay_seconds),
        period_seconds: Some(config.period_seconds),
        timeout_seconds: Some(config.timeout_seconds),
        failure_threshold: Some(config.failure_threshold),
        ..Default::default()
    };

    match config.probe_type {
        ProbeType::Http => {
            probe.http_get = Some(HTTPGetAction {
                path: Some(config.path.clone()),
                port: IntOrString::String(first_port),
                ..Default::default()
            });
        }
        ProbeType::Tcp => {
            probe.tcp_socket = Some(TCPSocketAction {
                port: IntOrString::String(first_port),
                ..Default::default()
            });
        }
        ProbeType::Exec => {
            probe.exec = Some(ExecAction {
                command: Some(config.command.clone()),
            });
        }
    }

    probe
}

/// Build a startup probe from the liveness config with generous timeouts.
/// This gives containers up to 600s to start before the liveness probe takes over.
///
/// 600s, not the more common 300s: a real MediaStack deploys many apps at once, and a
/// modest node (the operator's actual target — home servers, not a beefy cluster) sees
/// heavy CPU contention for the first minute or so while every container pulls its image
/// and starts. Measured directly: deploying all 14 apps at once on a kind node briefly
/// saturated 4+ CPU cores (350-440% in `docker stats`), which stretched a slow-starting
/// app's own network calls well past 300s in testing (#764) even though the same calls
/// completed in well under a second in isolation, with no contention. 300s only budgets
/// for one app's own worst-case startup, not for what "many apps at once" does to that
/// budget.
fn build_startup_probe(liveness_config: &ProbeConfig, svc_spec: &ServiceSpec) -> Probe {
    let mut probe = build_probe(liveness_config, svc_spec);
    probe.initial_delay_seconds = None; // K8s strips default 0, avoid drift
    probe.period_seconds = Some(10);
    probe.timeout_seconds = Some(5);
    probe.failure_threshold = Some(60);
    probe
}

fn build_init_containers(
    app: &ServarrApp,
    image: &str,
    security_context: &SecurityContext,
    uid: i64,
    gid: i64,
) -> Vec<Container> {
    let mut init = Vec::new();

    // Transmission settings apply init container
    if matches!(app.spec.app, AppType::Transmission) {
        // Run as the app uid/gid explicitly.  The LinuxServer security profile drops
        // DAC_OVERRIDE from capabilities, so even root cannot read files owned by
        // another uid.  After a successful run the script chowns settings.json to
        // uid:gid, so subsequent restarts must also run as uid to retain read access.
        let init_sec = SecurityContext {
            run_as_user: Some(uid),
            run_as_group: Some(gid),
            ..security_context.clone()
        };
        let mut apply_settings_mounts = vec![
            VolumeMount {
                name: "config".into(),
                mount_path: "/config".into(),
                ..Default::default()
            },
            VolumeMount {
                name: "scripts".into(),
                mount_path: "/scripts".into(),
                read_only: Some(true),
                ..Default::default()
            },
        ];
        if app.spec.admin_credentials.is_some() {
            apply_settings_mounts.push(VolumeMount {
                name: "admin-credentials".into(),
                mount_path: "/run/secrets/admin".into(),
                read_only: Some(true),
                ..Default::default()
            });
        }
        init.push(Container {
            name: "apply-settings".into(),
            image: Some(image.to_string()),
            command: Some(vec!["/bin/sh".into(), "/scripts/apply-settings.sh".into()]),
            security_context: Some(init_sec),
            volume_mounts: Some(apply_settings_mounts),
            ..Default::default()
        });
    }

    // Bazarr configure init container
    if matches!(app.spec.app, AppType::Bazarr) {
        let init_sec = SecurityContext {
            run_as_user: Some(uid),
            run_as_group: Some(gid),
            ..security_context.clone()
        };
        let bazarr_init_mounts = vec![
            VolumeMount {
                name: "config".into(),
                mount_path: "/config".into(),
                ..Default::default()
            },
            VolumeMount {
                name: "bazarr-init-scripts".into(),
                mount_path: "/scripts".into(),
                read_only: Some(true),
                ..Default::default()
            },
            VolumeMount {
                name: "bazarr-api-key".into(),
                mount_path: "/run/secrets/api-key".into(),
                read_only: Some(true),
                ..Default::default()
            },
        ];
        init.push(Container {
            name: "bazarr-init".into(),
            image: Some(image.to_string()),
            command: Some(vec!["/bin/sh".into(), "/scripts/bazarr-init.sh".into()]),
            env: Some(vec![EnvVar {
                name: "BAZARR_API_KEY".into(),
                value_from: Some(EnvVarSource {
                    secret_key_ref: Some(SecretKeySelector {
                        name: common::child_name(app, "api-key"),
                        key: "api-key".into(),
                        optional: Some(false),
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }]),
            security_context: Some(init_sec),
            volume_mounts: Some(bazarr_init_mounts),
            ..Default::default()
        });
    }

    // Unpackerr configure init container: seeds /config/unpackerr.conf once from
    // spec.appConfig's UnpackerrConfig (#604). Each configured *arr instance's
    // API key is injected as its own env var, named to match the placeholder
    // build_unpackerr_init() templated into the script.
    if matches!(app.spec.app, AppType::Unpackerr) {
        let init_sec = SecurityContext {
            run_as_user: Some(uid),
            run_as_group: Some(gid),
            ..security_context.clone()
        };
        let unpackerr_config = match &app.spec.app_config {
            Some(AppConfig::Unpackerr(c)) => c.clone(),
            _ => servarr_crds::UnpackerrConfig::default(),
        };
        // url is passed via its own plain env var, not baked into the script as
        // literal text -- build_unpackerr_init()'s heredoc is unquoted (so the
        // api_key env var can expand), and a CRD-controlled string embedded
        // directly into that body would be re-evaluated by the shell for
        // `$(...)`/backtick command substitution (#776).
        let mut env = Vec::new();
        for (instance, api_key_env_var, url_env_var) in [
            (
                &unpackerr_config.sonarr,
                "UNPACKERR_SONARR_0_APIKEY",
                "UNPACKERR_SONARR_0_URL",
            ),
            (
                &unpackerr_config.radarr,
                "UNPACKERR_RADARR_0_APIKEY",
                "UNPACKERR_RADARR_0_URL",
            ),
            (
                &unpackerr_config.lidarr,
                "UNPACKERR_LIDARR_0_APIKEY",
                "UNPACKERR_LIDARR_0_URL",
            ),
            (
                &unpackerr_config.readarr,
                "UNPACKERR_READARR_0_APIKEY",
                "UNPACKERR_READARR_0_URL",
            ),
        ] {
            if let Some(instance) = instance {
                env.push(EnvVar {
                    name: api_key_env_var.to_string(),
                    value_from: Some(EnvVarSource {
                        secret_key_ref: Some(SecretKeySelector {
                            name: instance.api_key_secret.clone(),
                            key: "api-key".into(),
                            optional: Some(false),
                        }),
                        ..Default::default()
                    }),
                    ..Default::default()
                });
                env.push(EnvVar {
                    name: url_env_var.to_string(),
                    // Escape `$(` per Kubernetes' own convention so a CRD-supplied
                    // url can't trigger the kubelet's own $(OTHER_VAR) env-var
                    // substitution and leak a sibling env var's value (e.g. the
                    // api_key one above) into this plain, non-secret value.
                    value: Some(instance.url.replace("$(", "$$(")),
                    ..Default::default()
                });
            }
        }
        init.push(Container {
            name: "unpackerr-init".into(),
            image: Some(image.to_string()),
            command: Some(vec!["/bin/sh".into(), "/scripts/unpackerr-init.sh".into()]),
            env: Some(env),
            security_context: Some(init_sec),
            volume_mounts: Some(vec![
                VolumeMount {
                    name: "config".into(),
                    mount_path: "/config".into(),
                    ..Default::default()
                },
                VolumeMount {
                    name: "unpackerr-init-scripts".into(),
                    mount_path: "/scripts".into(),
                    read_only: Some(true),
                    ..Default::default()
                },
            ]),
            ..Default::default()
        });
    }

    // SABnzbd tar-unpack init container (installs tools)
    if let Some(AppConfig::Sabnzbd(ref sc)) = app.spec.app_config
        && sc.tar_unpack
    {
        init.push(Container {
            name: "install-tar-tools".into(),
            image: Some(image.to_string()),
            command: Some(vec![
                "/bin/sh".into(),
                "/tar-scripts/install-tar-tools.sh".into(),
            ]),
            security_context: Some(security_context.clone()),
            volume_mounts: Some(vec![VolumeMount {
                name: "tar-unpack-scripts".into(),
                mount_path: "/tar-scripts".into(),
                read_only: Some(true),
                ..Default::default()
            }]),
            ..Default::default()
        });
    }

    // SABnzbd host_whitelist init container
    if let Some(AppConfig::Sabnzbd(ref sc)) = app.spec.app_config
        && !sc.host_whitelist.is_empty()
    {
        let whitelist_csv = sc.host_whitelist.join(", ");
        init.push(Container {
            name: "apply-whitelist".into(),
            image: Some(image.to_string()),
            command: Some(vec![
                "/bin/sh".into(),
                "/sabnzbd-scripts/apply-whitelist.sh".into(),
                whitelist_csv,
            ]),
            security_context: Some(security_context.clone()),
            volume_mounts: Some(vec![
                VolumeMount {
                    name: "config".into(),
                    mount_path: "/config".into(),
                    ..Default::default()
                },
                VolumeMount {
                    name: "sabnzbd-scripts".into(),
                    mount_path: "/sabnzbd-scripts".into(),
                    read_only: Some(true),
                    ..Default::default()
                },
            ]),
            ..Default::default()
        });
    }

    // Seerr config-volume ownership migration init container (#535). Seerr runs as a
    // fixed uid/gid (1000:1000, not configurable via PUID/PGID like the LinuxServer image
    // it may be replacing on an Overseerr->Seerr migration), and unlike Transmission/Bazarr
    // it has no built-in mechanism to self-chown its config volume. An inherited volume
    // still owned by the old app's uid/gid leaves Seerr unable to write its config,
    // crash-looping on permission errors. Conditionally chown per-entry (find only touches
    // mismatched files) rather than a blanket `chown -R` every reconcile -- and, unlike a
    // top-level-only check-then-recurse, this is resumable: an init container killed
    // mid-migration (eviction, OOM) leaves some descendants still mismatched, and the next
    // run's `find` picks those back up instead of skipping the whole tree because the root
    // entry alone now reports the target uid. Must run as root with the same
    // CHOWN/FOWNER/SETGID/SETUID capability set the LinuxServer profile above uses (the base
    // NonRoot profile drops all capabilities): the migration requires elevated permission
    // precisely because the current owner is unknown/mismatched.
    //
    // Only inject this when the user asks for it (#547), uid/gid/security are all left at
    // their defaults, and the config volume is operator-provisioned (no
    // `existingClaimName`). This keeps the chown target
    // (`uid`/`gid` here) always in lockstep with what the main container actually runs as
    // (`build_security_contexts` derives `run_as_user`/`run_as_group` from
    // `app.spec.security`, a field independent of `uid`/`gid` -- if a caller overrode one
    // without the other, this container would chown to a uid the app doesn't run as, and
    // repeat that every pod start). It also closes a confused-deputy path: without this
    // gate, a caller with only `create servarrapps` RBAC could set `spec.uid: 0` or point
    // `existingClaimName` at another workload's PVC and get the operator to run a
    // root+CHOWN container against it. A user who has deliberately customized any of these
    // is also better positioned to manage the migration themselves.
    if matches!(app.spec.app, AppType::Seerr)
        && migrates_config_ownership(app)
        && app.spec.uid.is_none()
        && app.spec.gid.is_none()
        && app.spec.security.is_none()
        && !config_volume_uses_existing_claim(app)
    {
        let chown_script = format!(
            "find /app/config \\( \\! -user {uid} -o \\! -group {gid} \\) \
             -exec chown -h {uid}:{gid} {{}} +"
        );
        init.push(Container {
            name: "migrate-config-ownership".into(),
            image: Some(image.to_string()),
            command: Some(vec!["/bin/sh".into(), "-c".into(), chown_script]),
            security_context: Some(SecurityContext {
                run_as_user: Some(0),
                run_as_group: Some(0),
                run_as_non_root: Some(false),
                allow_privilege_escalation: Some(false),
                capabilities: Some(Capabilities {
                    drop: Some(vec!["ALL".into()]),
                    add: Some(vec![
                        "CHOWN".into(),
                        "FOWNER".into(),
                        "SETGID".into(),
                        "SETUID".into(),
                    ]),
                }),
                ..security_context.clone()
            }),
            volume_mounts: Some(vec![VolumeMount {
                name: "config".into(),
                mount_path: "/app/config".into(),
                ..Default::default()
            }]),
            ..Default::default()
        });
    }

    init
}

/// Whether the app's `config` volume is bound to a user-supplied claim rather than one the
/// operator provisions and owns. Skip privileged migration containers on user-supplied
/// claims -- the operator should never chown storage it didn't create.
fn migrates_config_ownership(app: &ServarrApp) -> bool {
    matches!(app.spec.app_config, Some(AppConfig::Seerr(ref sc)) if sc.migrate_config_ownership)
}

fn config_volume_uses_existing_claim(app: &ServarrApp) -> bool {
    app.spec
        .persistence
        .as_ref()
        .into_iter()
        .flat_map(|p| p.volumes.iter())
        .any(|v| v.name == "config" && v.existing_claim_name.is_some())
}

/// Build SSH bastion init containers for host key generation and entry.sh patching.
fn build_ssh_bastion_init_containers(
    init: &mut Vec<Container>,
    app: &ServarrApp,
    image: &str,
    security_context: &SecurityContext,
) {
    let ssh_config = match app.spec.app_config {
        Some(AppConfig::SshBastion(ref sc)) => sc,
        _ => return,
    };

    // Host key generation init container
    let keygen_script = r#"#!/bin/sh
set -e
KEY_DIR="/etc/ssh/keys"
mkdir -p "$KEY_DIR"
# Generate host keys if they don't exist
for type in rsa ecdsa ed25519; do
  key_file="$KEY_DIR/ssh_host_${type}_key"
  if [ ! -f "$key_file" ]; then
    echo "Generating $type host key..."
    ssh-keygen -t "$type" -f "$key_file" -N "" -q
  fi
done
echo "Host keys ready."
"#;

    init.push(Container {
        name: "generate-host-keys".into(),
        image: Some(image.to_string()),
        command: Some(vec!["/bin/sh".into(), "-c".into(), keygen_script.into()]),
        security_context: Some(security_context.clone()),
        volume_mounts: Some(vec![VolumeMount {
            name: "host-keys".into(),
            mount_path: "/etc/ssh/keys".into(),
            ..Default::default()
        }]),
        ..Default::default()
    });

    if ssh_config.users.iter().any(|u| !u.public_keys.is_empty()) {
        // Copy authorized_keys from Secret staging path to emptyDir with proper permissions.
        // sshd StrictModes requires non-world-writable directory; 700 satisfies it.
        let copy_keys_script = r#"#!/bin/sh
set -e
mkdir -p /etc/authorized_keys
for f in /etc/authorized_keys.src/*; do cp "$f" /etc/authorized_keys/; done
chmod 700 /etc/authorized_keys
chmod 644 /etc/authorized_keys/*
chown -R root:root /etc/authorized_keys
echo "Authorized keys copied and permissions set."
"#;

        init.push(Container {
            name: "copy-authorized-keys".into(),
            image: Some(image.to_string()),
            command: Some(vec!["/bin/sh".into(), "-c".into(), copy_keys_script.into()]),
            security_context: Some(security_context.clone()),
            volume_mounts: Some(vec![
                VolumeMount {
                    name: "authorized-keys-src".into(),
                    mount_path: "/etc/authorized_keys.src".into(),
                    read_only: Some(true),
                    ..Default::default()
                },
                VolumeMount {
                    name: "authorized-keys".into(),
                    mount_path: "/etc/authorized_keys".into(),
                    ..Default::default()
                },
            ]),
            ..Default::default()
        });
    }

    // Patch entry.sh to no longer skip chown/chmod on authorized_keys
    // (they're now in a writable emptyDir with proper permissions from copy-authorized-keys)
    // and install restricted-rsync if in that mode
    let mut patch_script = String::from(ENTRY_PATCH_SCRIPT);

    if ssh_config
        .users
        .iter()
        .any(|u| u.mode == SshMode::RestrictedRsync || u.mode == SshMode::Rsync)
    {
        patch_script.push_str(
            r#"# Install rsync (required for rsync/restricted-rsync modes)
apk add --no-cache rsync >/dev/null || { echo "Cannot install rsync: apk add failed. Check that the pod can reach the Alpine package mirror." >&2; exit 1; }
"#,
        );
    }

    // Collect any non-default shells requested by users and install their packages.
    let shell_packages: Vec<&str> = ssh_config
        .users
        .iter()
        .filter_map(|u| shell_to_apk_package(u.shell.as_deref()))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();

    if !shell_packages.is_empty() {
        // The names come from shell_to_apk_package, a fixed list. No spec value reaches the shell.
        let pkgs = shell_packages.join(" ");
        patch_script.push_str(&format!(
            "# Install shells requested by users\napk add --no-cache {pkgs} >/dev/null || {{ echo 'Cannot install shells {pkgs}: apk add failed. Check that the pod can reach the Alpine package mirror.' >&2; exit 1; }}\n"
        ));
    }

    init.push(Container {
        name: "patch-entry".into(),
        image: Some(image.to_string()),
        command: Some(vec!["/bin/sh".into(), "-c".into(), patch_script]),
        security_context: Some(security_context.clone()),
        ..Default::default()
    });

    // Shell mode: set up per-user ~/.ssh directories with correct ownership and permissions.
    // The PVCs are mounted read-write; this init container initialises them on first boot
    // and is idempotent on subsequent restarts.
    let shell_users: Vec<_> = ssh_config
        .users
        .iter()
        .filter(|u| u.mode == SshMode::Shell)
        .collect();
    if !shell_users.is_empty() {
        let setup_cmds: String = shell_users
            .iter()
            .map(|u| {
                format!(
                    "mkdir -p /home/{name}/.ssh\nchown {uid}:{gid} /home/{name}/.ssh\nchmod 700 /home/{name}/.ssh",
                    name = u.name,
                    uid = u.uid,
                    gid = u.gid,
                )
            })
            .collect::<Vec<_>>()
            .join("\n");

        let setup_script =
            format!("#!/bin/sh\nset -e\n{setup_cmds}\necho 'SSH home dirs ready.'\n");

        let setup_mounts: Vec<VolumeMount> = shell_users
            .iter()
            .map(|u| VolumeMount {
                name: format!("ssh-home-{}", u.name),
                mount_path: format!("/home/{}/.ssh", u.name),
                ..Default::default()
            })
            .collect();

        init.push(Container {
            name: "setup-ssh-home".into(),
            image: Some(image.to_string()),
            command: Some(vec!["/bin/sh".into(), "-c".into(), setup_script]),
            security_context: Some(security_context.clone()),
            volume_mounts: Some(setup_mounts),
            ..Default::default()
        });
    }
}

/// For Transmission with auth enabled, automatically switch to exec probes
/// that use curl with credentials, matching the legacy Helm chart behavior.
fn maybe_override_probes_for_auth(app: &ServarrApp, probes: &ProbeSpec) -> ProbeSpec {
    // A Transmission RPC whitelist, which the operator's defaults enable, rejects a plain HTTP
    // probe from the node (403). curl against localhost always passes, and it is the only
    // probe that survives an image that enables auth without the operator supplying it (#879).
    let has_operator_credentials = app.spec.admin_credentials.is_some()
        || app
            .spec
            .app_config
            .as_ref()
            .is_some_and(|c| matches!(c, AppConfig::Transmission(tc) if tc.auth.is_some()));
    if !matches!(app.spec.app, AppType::Transmission)
        || !matches!(probes.liveness.probe_type, ProbeType::Http)
    {
        return probes.clone();
    }

    let command = if has_operator_credentials {
        vec![
            "/bin/sh".into(),
            "-c".into(),
            r#"curl -sf -u "$USER:$PASS" http://localhost:9091/ >/dev/null"#.into(),
        ]
    } else {
        vec![
            "/bin/sh".into(),
            "-c".into(),
            "curl -sf http://localhost:9091/ >/dev/null".into(),
        ]
    };

    ProbeSpec {
        liveness: ProbeConfig {
            probe_type: ProbeType::Exec,
            command: command.clone(),
            initial_delay_seconds: probes.liveness.initial_delay_seconds,
            period_seconds: probes.liveness.period_seconds,
            timeout_seconds: probes.liveness.timeout_seconds,
            failure_threshold: probes.liveness.failure_threshold,
            ..Default::default()
        },
        readiness: ProbeConfig {
            probe_type: ProbeType::Exec,
            command,
            initial_delay_seconds: probes.readiness.initial_delay_seconds,
            period_seconds: probes.readiness.period_seconds,
            timeout_seconds: probes.readiness.timeout_seconds,
            failure_threshold: probes.readiness.failure_threshold,
            ..Default::default()
        },
    }
}
