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

fn any_app_type() -> impl Strategy<Value = AppType> {
    prop_oneof![
        Just(AppType::Cleanuparr),
        Just(AppType::Houndarr),
        Just(AppType::Unpackerr),
        Just(AppType::Sonarr),
        Just(AppType::Radarr),
        Just(AppType::Sabnzbd)
    ]
}

fn config_volume(allow_cluster_default: bool) -> PvcVolume {
    PvcVolume {
        name: "config".into(),
        mount_path: "/config".into(),
        allow_cluster_default,
        ..Default::default()
    }
}

fn class_of(claim: &k8s_openapi::api::core::v1::PersistentVolumeClaim) -> Option<String> {
    claim
        .spec
        .as_ref()
        .and_then(|spec| spec.storage_class_name.clone())
}

fn claim_named<'a>(
    plan: &'a servarr_resources::pvc::PvcPlan,
    name: &str,
) -> Option<&'a k8s_openapi::api::core::v1::PersistentVolumeClaim> {
    plan.claims
        .iter()
        .find(|claim| claim.metadata.name.as_deref() == Some(name))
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
        prop_assert!(!plan
            .blocked_config_claims
            .iter()
            .any(|(volume, _)| volume == &name));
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
            let refused = plan
                .blocked_config_claims
                .iter()
                .any(|(volume, _)| volume == name);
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
        // A refused claim is still owned, so orphan cleanup must be able to detach it. This
        // holds for the generated volumes and for the compiled defaults alike.
        for (name, _) in &generated {
            let claim_name = format!("media-app-{name}");
            prop_assert!(
                plan.claim_names.contains(&claim_name),
                "volume {} must contribute {} to claim_names: {:?}",
                name,
                claim_name,
                plan.claim_names
            );
        }
        let unique: std::collections::HashSet<&String> = plan.claim_names.iter().collect();
        prop_assert_eq!(
            unique.len(),
            plan.claim_names.len(),
            "claim_names must be a set: {:?}",
            plan.claim_names
        );
    }

    /// The resolution order for a protected config volume: the operator default outranks the
    /// cluster-default opt-in, and the opt-in outranks refusal (#820).
    #[test]
    fn protected_config_precedence(
        app_type in protected_app_type(),
        allow_cluster_default in any::<bool>(),
        operator_default in prop::option::of("[a-z][a-z0-9-]{0,10}"),
    ) {
        let plan = servarr_resources::pvc::build_all(
            &app_of(app_type, vec![config_volume(allow_cluster_default)]),
            operator_default.as_deref(),
        )
        .expect("plan");
        let claim = claim_named(&plan, "media-app-config");
        match (operator_default, allow_cluster_default) {
            (Some(default), _) => {
                let claim = claim.expect("operator default creates the claim");
                prop_assert_eq!(class_of(claim), Some(default));
                prop_assert!(plan.blocked_config_claims.is_empty());
            }
            (None, true) => {
                let claim = claim.expect("the opt-in creates the claim");
                prop_assert_eq!(class_of(claim), None);
                prop_assert!(plan.blocked_config_claims.is_empty());
            }
            (None, false) => {
                prop_assert!(claim.is_none(), "no class resolved, so no claim is created");
                prop_assert_eq!(plan.blocked_config_claims.len(), 1);
                prop_assert_eq!(plan.blocked_config_claims[0].1.as_str(), "media-app-config");
            }
        }
    }

    /// `protected_claims` is what the controller reads to report config-storage health and to
    /// publish the migration advisory, so it must match the claims that were created.
    #[test]
    fn protected_claims_match_the_created_claims(
        app_type in any_app_type(),
        allow_cluster_default in any::<bool>(),
        operator_default in prop::option::of("[a-z][a-z0-9-]{0,10}"),
    ) {
        let protected = matches!(
            app_type,
            AppType::Cleanuparr | AppType::Houndarr | AppType::Unpackerr
        );
        let plan = servarr_resources::pvc::build_all(
            &app_of(app_type, vec![config_volume(allow_cluster_default)]),
            operator_default.as_deref(),
        )
        .expect("plan");
        let entries: Vec<&(String, Option<String>)> = plan
            .protected_claims
            .iter()
            .filter(|(name, _)| name == "media-app-config")
            .collect();
        if !protected {
            prop_assert!(entries.is_empty(), "only a protected app reports config storage");
            return Ok(());
        }
        match claim_named(&plan, "media-app-config") {
            Some(claim) => {
                prop_assert_eq!(entries.len(), 1, "exactly one entry per created claim");
                prop_assert_eq!(&entries[0].1, &class_of(claim));
            }
            None => prop_assert!(entries.is_empty(), "a refused claim is not protected_claims"),
        }
    }
}
