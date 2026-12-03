//! Property tests for the config-storage resolution (#820).

use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use proptest::prelude::*;
use servarr_crds::{AppType, PersistenceSpec, PvcVolume, ServarrApp, ServarrAppSpec};

fn app_of(app_type: AppType, volumes: Vec<PvcVolume>) -> ServarrApp {
    let mut app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("media-app".into()),
            namespace: Some("media".into()),
            uid: Some("uid-pbt".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: app_type,
            ..Default::default()
        },
        status: None,
    };
    app.spec.persistence = Some(PersistenceSpec {
        volumes,
        ..Default::default()
    });
    app
}

fn protected_app_type() -> impl Strategy<Value = AppType> {
    prop_oneof![
        Just(AppType::Cleanuparr),
        Just(AppType::Houndarr),
        Just(AppType::Unpackerr)
    ]
}

proptest! {
    /// An explicit class always wins, whatever the app, volume name, opt-in, or default.
    #[test]
    fn explicit_class_always_wins(
        app_type in protected_app_type(),
        name in "[a-z][a-z0-9-]{0,8}",
        mount in "/[a-z]{1,6}",
        class in "[a-z][a-z0-9-]{0,10}",
        allow_cluster_default in any::<bool>(),
        operator_default in prop::option::of("[a-z][a-z0-9-]{0,10}"),
    ) {
        let vol = PvcVolume {
            name,
            mount_path: mount,
            storage_class: class.clone(),
            allow_cluster_default,
            ..Default::default()
        };
        let name = vol.name.clone();
        let plan = servarr_resources::pvc::build_all(&app_of(app_type, vec![vol]), operator_default.as_deref())
            .expect("plan");
        // The resolved persistence set also restores the app's compiled default volumes.
        let wanted = format!("media-app-{name}");
        let claim = plan
            .claims
            .iter()
            .find(|c| c.metadata.name.as_deref() == Some(wanted.as_str()))
            .expect("claim for the generated volume");
        prop_assert_eq!(
            claim.spec.as_ref().and_then(|s| s.storage_class_name.clone()),
            Some(class)
        );
        prop_assert!(!plan.blocked_config_volumes.contains(&name));
    }

    /// Every volume without an existing claim yields exactly one claim or one refusal, and
    /// every claim name it could create lands in the cleanup list.
    #[test]
    fn every_volume_is_accounted_for(
        app_type in protected_app_type(),
        volumes in prop::collection::vec(
            ("[a-z][a-z0-9-]{0,8}", prop::option::of("[a-z][a-z0-9-]{0,10}")),
            0..5,
        ),
        operator_default in prop::option::of("[a-z][a-z0-9-]{0,10}"),
    ) {
        // Duplicate names would make the assertion ambiguous; keep the generated set unique.
        // Both the name and the mount path must be unique; the validator rejects a
        // collision, and this property is about the resolution, not the validator.
        let mut seen = std::collections::HashSet::new();
        let vols: Vec<PvcVolume> = volumes
            .into_iter()
            .enumerate()
            .filter(|(_, (name, _))| seen.insert(name.clone()))
            .map(|(index, (name, storage_class))| PvcVolume {
                name,
                mount_path: format!("/m{index}"),
                storage_class: storage_class.unwrap_or_default(),
                ..Default::default()
            })
            .collect();
        let generated: Vec<(String, String)> = vols
            .iter()
            .map(|v| (v.name.clone(), v.mount_path.clone()))
            .collect();
        let plan = servarr_resources::pvc::build_all(&app_of(app_type, vols), operator_default.as_deref())
            .expect("plan");

        // The compiled default volumes are restored too, so check the generated ones only.
        for (name, _) in &generated {
            let claim_name = format!("media-app-{name}");
            let claimed = plan
                .claims
                .iter()
                .any(|c| c.metadata.name.as_deref() == Some(claim_name.as_str()));
            let refused = plan.blocked_config_volumes.contains(name);
            prop_assert!(
                claimed ^ refused,
                "volume {} must be claimed or refused, not both or neither",
                name
            );
        }
        for claim in &plan.claims {
            let name = claim.metadata.name.clone().expect("claim name");
            prop_assert!(
                plan.claim_names.contains(&name),
                "claim {} missing from claim_names",
                name
            );
        }
    }
}
