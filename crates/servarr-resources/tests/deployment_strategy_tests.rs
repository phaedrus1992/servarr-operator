//! A Deployment with a config volume never runs two pods at once (#1167).

use servarr_crds::{AppType, ServarrApp, ServarrAppSpec};

fn strategy(app_type: AppType) -> Option<String> {
    let mut app = ServarrApp::new(
        "app",
        ServarrAppSpec {
            app: app_type,
            ..Default::default()
        },
    );
    app.metadata.namespace = Some("media".into());
    app.metadata.uid = Some("uid-app".into());
    let deployment = servarr_resources::deployment::build(&app, &Default::default())
        .expect("build the deployment");
    deployment.spec?.strategy?.type_
}

#[test]
fn an_app_with_a_config_volume_is_recreated_on_update() {
    for app_type in [AppType::Sonarr, AppType::Bazarr, AppType::Jellyfin] {
        assert_eq!(
            strategy(app_type.clone()).as_deref(),
            Some("Recreate"),
            "{app_type}"
        );
    }
}
