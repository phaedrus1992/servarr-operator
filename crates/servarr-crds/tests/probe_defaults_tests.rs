//! Probe defaults for app types: probe type, timing, and paths.

use servarr_crds::*;

#[test]
fn ssh_bastion_uses_tcp_probes() {
    let defaults = AppDefaults::try_for_app(&AppType::SshBastion).unwrap();

    assert!(matches!(
        defaults.probes.liveness.probe_type,
        Some(ProbeType::Tcp)
    ));
    assert!(matches!(
        defaults.probes.readiness.probe_type,
        Some(ProbeType::Tcp)
    ));
}

#[test]
fn transmission_uses_tcp_probes() {
    // The RPC IP whitelist can return 403 to a kubelet HTTP probe while the daemon
    // is ready, so the probe must not depend on an HTTP status.
    let defaults = AppDefaults::try_for_app(&AppType::Transmission).unwrap();

    assert!(matches!(
        defaults.probes.liveness.probe_type,
        Some(ProbeType::Tcp)
    ));
    assert!(matches!(
        defaults.probes.readiness.probe_type,
        Some(ProbeType::Tcp)
    ));
}

#[test]
fn partial_probe_override_keeps_the_app_probe_type() {
    // A partial override must not revert a TCP default to HTTP. probe_type is None
    // when the CR omits it, and merge_with inherits the app default.
    let defaults = AppDefaults::try_for_app(&AppType::Transmission).unwrap();
    let user = ProbeSpec {
        liveness: ProbeConfig {
            initial_delay_seconds: 60,
            ..Default::default()
        },
        readiness: ProbeConfig::default(),
    };

    let merged = user.merge_with(&defaults.probes);

    assert!(matches!(merged.liveness.probe_type, Some(ProbeType::Tcp)));
    assert_eq!(merged.liveness.initial_delay_seconds, 60);
}

#[test]
fn tcp_probe_liveness_parameters() {
    let defaults = AppDefaults::try_for_app(&AppType::SshBastion).unwrap();
    let liveness = &defaults.probes.liveness;

    assert_eq!(liveness.initial_delay_seconds, 30);
    assert_eq!(liveness.period_seconds, 10);
    // #173: 5s timeout / 5 failures gives .NET *arr apps room for GC pauses
    // without silently disabling liveness detection.
    assert_eq!(liveness.timeout_seconds, 5);
    assert_eq!(liveness.failure_threshold, 5);
    // TCP probes inherit the default path from ProbeConfig::default() but it is
    // unused at runtime -- the operator ignores `path` for Tcp probe types.
}

#[test]
fn tcp_probe_readiness_parameters() {
    let defaults = AppDefaults::try_for_app(&AppType::SshBastion).unwrap();
    let readiness = &defaults.probes.readiness;

    assert_eq!(readiness.initial_delay_seconds, 10);
    assert_eq!(readiness.period_seconds, 5);
    assert_eq!(readiness.timeout_seconds, 5);
    assert_eq!(readiness.failure_threshold, 5);
}

#[test]
fn tcp_probes_have_empty_command() {
    let defaults = AppDefaults::try_for_app(&AppType::SshBastion).unwrap();
    assert!(defaults.probes.liveness.command.is_empty());
    assert!(defaults.probes.readiness.command.is_empty());
}

// ---------------------------------------------------------------------------
// HTTP probe apps for comparison (ensure they are NOT tcp)
// ---------------------------------------------------------------------------

#[test]
fn http_apps_use_http_probes_not_tcp() {
    let http_apps = vec![
        AppType::Sonarr,
        AppType::Radarr,
        AppType::Lidarr,
        AppType::Prowlarr,
    ];

    for app_type in &http_apps {
        let defaults = AppDefaults::try_for_app(app_type).unwrap();
        assert!(
            matches!(defaults.probes.liveness.probe_type, Some(ProbeType::Http)),
            "{app_type} should use Http liveness probe"
        );
        assert!(
            matches!(defaults.probes.readiness.probe_type, Some(ProbeType::Http)),
            "{app_type} should use Http readiness probe"
        );
        assert!(
            !defaults.probes.liveness.path.is_empty(),
            "{app_type} should have a probe path"
        );
    }
}

// ---------------------------------------------------------------------------
// ProbeConfig default values
// ---------------------------------------------------------------------------

#[test]
fn probe_config_default_leaves_probe_type_unset() {
    let probe = ProbeConfig::default();
    // None inherits the app default; the HTTP fallback is applied at build time.
    assert!(probe.probe_type.is_none());
    assert_eq!(probe.path, "/");
    assert!(probe.command.is_empty());
    assert_eq!(probe.initial_delay_seconds, 30);
    assert_eq!(probe.period_seconds, 10);
    assert_eq!(probe.timeout_seconds, 5);
    assert_eq!(probe.failure_threshold, 5);
}
