//! Deployment probe construction tests.

use k8s_openapi::api::apps::v1::Deployment;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use servarr_crds::*;

fn build_deployment(app: &ServarrApp) -> Deployment {
    servarr_resources::deployment::build(app, &std::collections::HashMap::new()).unwrap()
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
                    probe_type: Some(ProbeType::Tcp),
                    initial_delay_seconds: 60,
                    period_seconds: 20,
                    timeout_seconds: 5,
                    failure_threshold: 5,
                    ..Default::default()
                },
                readiness: ProbeConfig {
                    probe_type: Some(ProbeType::Tcp),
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
