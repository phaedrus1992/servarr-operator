//! Small constructors shared by the compiled app defaults.
//!
//! Split out of `defaults/mod.rs` to keep that module inside the size budget.

use super::*;

pub(super) fn image(repo: &str, tag: &str) -> ImageSpec {
    ImageSpec {
        repository: repo.into(),
        tag: tag.into(),
        digest: String::new(),
        pull_policy: "IfNotPresent".into(),
    }
}

pub(super) fn pvc(name: &str, mount: &str, size: &str) -> PvcVolume {
    PvcVolume {
        name: name.into(),
        mount_path: mount.into(),
        access_mode: "ReadWriteOnce".into(),
        size: size.into(),
        storage_class: String::new(),
        existing_claim_name: None,
        allow_cluster_default: false,
    }
}

pub(super) fn sport(name: &str, port: i32) -> ServicePort {
    ServicePort {
        name: name.into(),
        port,
        protocol: "TCP".into(),
        container_port: None,
        host_port: None,
    }
}

pub(super) fn single_port_service(name: &str, port: i32) -> ServiceSpec {
    ServiceSpec {
        service_type: "ClusterIP".into(),
        ports: vec![sport(name, port)],
    }
}

pub(super) fn tcp_probes(liveness_delay: i32, readiness_delay: i32) -> ProbeSpec {
    ProbeSpec {
        liveness: ProbeConfig {
            probe_type: Some(ProbeType::Tcp),
            initial_delay_seconds: liveness_delay,
            period_seconds: 10,
            ..Default::default()
        },
        readiness: ProbeConfig {
            probe_type: Some(ProbeType::Tcp),
            initial_delay_seconds: readiness_delay,
            period_seconds: default_readiness_period(),
            ..Default::default()
        },
    }
}

pub(super) fn http_probes(path: &str, liveness_delay: i32, readiness_delay: i32) -> ProbeSpec {
    ProbeSpec {
        liveness: ProbeConfig {
            probe_type: Some(ProbeType::Http),
            path: path.into(),
            initial_delay_seconds: liveness_delay,
            period_seconds: 10,
            ..Default::default()
        },
        readiness: ProbeConfig {
            probe_type: Some(ProbeType::Http),
            path: path.into(),
            initial_delay_seconds: readiness_delay,
            period_seconds: default_readiness_period(),
            ..Default::default()
        },
    }
}

pub(super) fn std_resources(
    cpu_limit: &str,
    mem_limit: &str,
    cpu_req: &str,
    mem_req: &str,
) -> ResourceRequirements {
    ResourceRequirements {
        limits: ResourceList {
            cpu: cpu_limit.into(),
            memory: mem_limit.into(),
        },
        requests: ResourceList {
            cpu: cpu_req.into(),
            memory: mem_req.into(),
        },
    }
}

pub(super) fn elevated_workload_resources() -> ResourceRequirements {
    std_resources("1", "2Gi", "100m", "512Mi")
}

pub(super) fn tz_env() -> EnvVar {
    EnvVar {
        name: "TZ".into(),
        value: "UTC".into(),
    }
}
