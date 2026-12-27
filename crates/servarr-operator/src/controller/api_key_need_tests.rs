//! Which app types read their API key Secret on each reconcile (#1003).

use servarr_crds::{AdminCredentialsSpec, ApiHealthCheckSpec, AppType, ServarrApp, ServarrAppSpec};

use super::servarr_api_key_needed;

fn needed(app: AppType, health: bool, admin: bool) -> bool {
    let spec = ServarrAppSpec {
        app,
        api_health_check: health.then(|| ApiHealthCheckSpec {
            enabled: true,
            ..Default::default()
        }),
        admin_credentials: admin.then(|| AdminCredentialsSpec {
            secret_name: "admin".into(),
        }),
        ..Default::default()
    };
    servarr_api_key_needed(&ServarrApp::new("app", spec))
}

#[test]
fn each_app_type_reads_the_key_only_for_a_feature_that_uses_it() {
    for app in AppType::ALL {
        for (health, admin) in [(false, false), (false, true), (true, false), (true, true)] {
            let want = match app {
                AppType::Sonarr
                | AppType::Radarr
                | AppType::Lidarr
                | AppType::Prowlarr
                | AppType::Sabnzbd => health || admin,
                AppType::Seerr => admin,
                _ => false,
            };
            assert_eq!(
                needed(app.clone(), health, admin),
                want,
                "{app:?} health={health} admin={admin}"
            );
        }
    }
}
