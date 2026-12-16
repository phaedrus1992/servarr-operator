//! Tracking of which Cleanuparr rules the operator created (#979).
//!
//! The operator stores the IDs of the rules it made in a ConfigMap. When a rule leaves the spec,
//! the operator disables it. When a rule with the same name exists but was not made by the
//! operator, the operator reports a conflict instead of taking it over.

use std::collections::BTreeMap;

use k8s_openapi::api::core::v1::ConfigMap;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::api::{Api, ListParams, Patch, PatchParams};
use kube::{Client, ResourceExt};
use serde::{Deserialize, Serialize};
use servarr_crds::ServarrApp;
use servarr_resources::common;

use super::Failure;
use crate::controller::FIELD_MANAGER;

/// The name of the ConfigMap that stores rule ownership.
const RULE_OWNERSHIP_MAP: &str = "cleanuparr-rules";

/// The ownership record for all rule types.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(super) struct RuleOwnership {
    /// Stall rule IDs by name.
    #[serde(default)]
    pub stall: BTreeMap<String, String>,
    /// Slow rule IDs by name.
    #[serde(default)]
    pub slow: BTreeMap<String, String>,
    /// Seeding rule IDs by (client_id, name).
    #[serde(default)]
    pub seeding: BTreeMap<String, BTreeMap<String, String>>,
}

/// Read the rule ownership record from the ConfigMap.
pub(super) async fn read_ownership(
    client: &Client,
    app: &ServarrApp,
) -> Result<RuleOwnership, Failure> {
    let ns = common::app_namespace(app);
    let map_name = common::child_name(app, RULE_OWNERSHIP_MAP);

    let maps = Api::<ConfigMap>::namespaced(client.clone(), &ns)
        .list(&ListParams::default().fields(&format!("metadata.name={map_name}")))
        .await
        .map_err(|e| Failure {
            reason: "ReadFailed",
            message: format!(
                "failed to read rule ownership: {}",
                crate::controller::kube_err_public_summary(&e)
            ),
        })?;

    let Some(map) = maps
        .items
        .into_iter()
        .find(|map| map.name_any() == map_name)
    else {
        return Ok(RuleOwnership::default());
    };

    let uid = app.uid();
    let owned = map
        .owner_references()
        .iter()
        .any(|o| Some(&o.uid) == uid.as_ref());
    if !owned {
        return Err(Failure {
            reason: "ConfigurationRequired",
            message: format!(
                "ConfigMap {map_name} exists and this app does not own it; delete or rename it"
            ),
        });
    }

    let data = map.data.unwrap_or_default();
    let json_str = data.get("ownership").map(|s| s.as_str()).unwrap_or("{}");

    serde_json::from_str(json_str).map_err(|e| Failure {
        reason: "ReadFailed",
        message: format!("failed to parse rule ownership: {}", e),
    })
}

/// Write the rule ownership record to the ConfigMap.
pub(super) async fn write_ownership(
    client: &Client,
    app: &ServarrApp,
    ownership: &RuleOwnership,
) -> Result<(), Failure> {
    let ns = common::app_namespace(app);
    let map_name = common::child_name(app, RULE_OWNERSHIP_MAP);

    let json_str = serde_json::to_string(ownership).map_err(|e| Failure {
        reason: "WriteFailed",
        message: format!("failed to serialize rule ownership: {}", e),
    })?;

    let map = ConfigMap {
        metadata: ObjectMeta {
            name: Some(map_name.clone()),
            namespace: Some(ns.clone()),
            labels: Some(common::labels(app)),
            owner_references: Some(vec![common::owner_reference(app)]),
            ..Default::default()
        },
        data: Some(BTreeMap::from([("ownership".to_string(), json_str)])),
        ..Default::default()
    };

    Api::<ConfigMap>::namespaced(client.clone(), &ns)
        .patch(
            &map_name,
            &PatchParams::apply(FIELD_MANAGER).force(),
            &Patch::Apply(&map),
        )
        .await
        .map(drop)
        .map_err(|e| Failure {
            reason: "WriteFailed",
            message: format!(
                "failed to save rule ownership: {}",
                crate::controller::kube_err_public_summary(&e)
            ),
        })
}

/// Record that the operator created a stall rule.
pub(super) fn record_stall_rule(ownership: &mut RuleOwnership, name: &str, id: &str) {
    ownership.stall.insert(name.to_lowercase(), id.to_string());
}

/// Record that the operator created a slow rule.
pub(super) fn record_slow_rule(ownership: &mut RuleOwnership, name: &str, id: &str) {
    ownership.slow.insert(name.to_lowercase(), id.to_string());
}

/// Record that the operator created a seeding rule.
pub(super) fn record_seeding_rule(
    ownership: &mut RuleOwnership,
    client_id: &str,
    name: &str,
    id: &str,
) {
    ownership
        .seeding
        .entry(client_id.to_string())
        .or_default()
        .insert(name.to_lowercase(), id.to_string());
}

/// Check if the operator owns a stall rule.
pub(super) fn owns_stall_rule<'a>(ownership: &'a RuleOwnership, name: &str) -> Option<&'a str> {
    ownership
        .stall
        .get(&name.to_lowercase())
        .map(|s| s.as_str())
}

/// Check if the operator owns a slow rule.
pub(super) fn owns_slow_rule<'a>(ownership: &'a RuleOwnership, name: &str) -> Option<&'a str> {
    ownership.slow.get(&name.to_lowercase()).map(|s| s.as_str())
}

/// Check if the operator owns a seeding rule.
pub(super) fn owns_seeding_rule<'a>(
    ownership: &'a RuleOwnership,
    client_id: &str,
    name: &str,
) -> Option<&'a str> {
    ownership
        .seeding
        .get(client_id)?
        .get(&name.to_lowercase())
        .map(|s| s.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ownership_round_trips_through_json() {
        let mut ownership = RuleOwnership::default();
        record_stall_rule(&mut ownership, "TestRule", "id-1");
        record_slow_rule(&mut ownership, "SlowRule", "id-2");
        record_seeding_rule(&mut ownership, "client-1", "SeedingRule", "id-3");

        let json = serde_json::to_string(&ownership).unwrap();
        let parsed: RuleOwnership = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.stall.get("testrule"), Some(&"id-1".to_string()));
        assert_eq!(parsed.slow.get("slowrule"), Some(&"id-2".to_string()));
        assert_eq!(
            parsed
                .seeding
                .get("client-1")
                .and_then(|m| m.get("seedingrule")),
            Some(&"id-3".to_string())
        );
    }

    #[test]
    fn ownership_lookup_is_case_insensitive() {
        let mut ownership = RuleOwnership::default();
        record_stall_rule(&mut ownership, "MyRule", "id-1");

        assert_eq!(owns_stall_rule(&ownership, "myrule"), Some("id-1"));
        assert_eq!(owns_stall_rule(&ownership, "MYRULE"), Some("id-1"));
        assert_eq!(owns_stall_rule(&ownership, "MyRule"), Some("id-1"));
    }
}
