//! The record of the cleanup rules that the operator made (#979).
//!
//! Design: docs/designs/971-cleanuparr-cleanup-rules-in-the-crd-with-sane-defaults.md

use std::collections::{BTreeMap, BTreeSet};

use k8s_openapi::api::core::v1::ConfigMap;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::api::{Api, ListParams, Patch, PatchParams};
use kube::runtime::watcher;
use kube::{Client, ResourceExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use servarr_api::RuleKind;
use servarr_crds::ServarrApp;
use servarr_resources::common;
use tracing::{info, warn};

use super::{Failure, failure};
use crate::controller::FIELD_MANAGER;

/// The suffix of the ConfigMap that stores the record.
const RULE_MAP: &str = "rule-ids";
const RULE_KEY: &str = "ownership";
/// The label that takes the record out of the watch of owned ConfigMaps.
const RECORD_LABEL: &str = "servarr.dev/rule-record";

/// The rules that the operator made, for each rule list. A list key is `stall`, `slow`,
/// `seeding/<client id>`, `deadTorrent`, or `unlinked`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct RuleOwnership(BTreeMap<String, Owned>);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Owned {
    /// Rule ids. For `deadTorrent` and `unlinked` they are download client ids.
    #[serde(default)]
    ids: BTreeSet<String>,
    /// Names of rules that a run is about to make. The id is not known before the next read.
    #[serde(default)]
    pending: BTreeSet<String>,
}

impl RuleOwnership {
    /// The record with no pending name. The status copy holds this form, so a create that
    /// fails does not change the status and start the next reconcile.
    fn settled(&self) -> Self {
        let mut settled = self.clone();
        settled.0.values_mut().for_each(|o| o.pending.clear());
        settled.prune();
        settled
    }

    pub(super) fn owns(&self, list: &str, id: &str) -> bool {
        self.0.get(list).is_some_and(|o| o.ids.contains(id))
    }

    pub(super) fn ids(&self, list: &str) -> impl Iterator<Item = &str> {
        self.0
            .get(list)
            .into_iter()
            .flat_map(|o| o.ids.iter().map(String::as_str))
    }

    /// Record a name before the create, so an interrupted run does not lose the rule.
    pub(super) fn claim_name(&mut self, list: &str, name: &str) {
        let owned = self.0.entry(list.to_owned()).or_default();
        owned.pending.insert(fold(name));
    }

    pub(super) fn claim_id(&mut self, list: &str, id: &str) {
        let owned = self.0.entry(list.to_owned()).or_default();
        owned.ids.insert(id.to_owned());
    }

    pub(super) fn forget(&mut self, list: &str, id: &str) {
        if let Some(owned) = self.0.get_mut(list) {
            owned.ids.remove(id);
        }
        self.prune();
    }

    /// Bring one list to what Cleanuparr holds: a pending name that exists gets its id, and
    /// an id or a pending name with no rule is dropped.
    pub(super) fn settle(&mut self, list: &str, rules: &Value) {
        let Some(owned) = self.0.get_mut(list) else {
            return;
        };
        let mut present = BTreeSet::new();
        for rule in rules.as_array().into_iter().flatten() {
            let Some(id) = rule.get("id").and_then(Value::as_str) else {
                continue;
            };
            let name = rule.get("name").and_then(Value::as_str);
            let claimed = name.is_some_and(|n| owned.pending.contains(&fold(n)));
            if claimed || owned.ids.contains(id) {
                present.insert(id.to_owned());
            }
        }
        owned.ids = present;
        owned.pending.clear();
        self.prune();
    }

    /// The download clients that have a record of seeding rules.
    pub(super) fn seeding_clients(&self) -> impl Iterator<Item = &str> {
        self.0.keys().filter_map(|k| k.strip_prefix("seeding/"))
    }

    /// Drop the record of each download client that Cleanuparr does not hold.
    pub(super) fn retain_clients(&mut self, saved: &BTreeSet<&str>) {
        self.0.retain(|list, owned| {
            if let Some(client) = list.strip_prefix("seeding/") {
                return saved.contains(client);
            }
            if list == "deadTorrent" || list == "unlinked" {
                owned.ids.retain(|id| saved.contains(id.as_str()));
            }
            true
        });
        self.prune();
    }

    fn prune(&mut self) {
        self.0
            .retain(|_, o| !o.ids.is_empty() || !o.pending.is_empty());
    }
}

/// The form of a rule name for a comparison. Cleanuparr trims a name and ignores its case.
pub(super) fn fold(name: &str) -> String {
    name.trim().to_lowercase()
}

/// The name of a stall or slow rule in a report.
pub(super) fn queue_label(kind: RuleKind, name: &str) -> String {
    let label = match kind {
        RuleKind::Stall => "stallRule",
        RuleKind::Slow => "slowRule",
    };
    format!("{label}/{name}")
}

/// The name of a seeding rule in a report. `client` is the ref of the spec, or the client id.
pub(super) fn seeding_label(client: &str, name: &str) -> String {
    format!("seedingRule/{client}/{name}")
}

/// The list key of the seeding rules of one download client.
pub(super) fn seeding_list(client_id: &str) -> String {
    format!("seeding/{client_id}")
}

/// The watch of owned ConfigMaps. A reconcile writes the record, and a watch of it would start
/// the next reconcile at once, without a limit while a rule write keeps failing.
pub(in crate::controller) fn owned_config_map_watch() -> watcher::Config {
    watcher::Config::default().labels(&format!("!{RECORD_LABEL}"))
}

/// The manager of the copy in the status. A shared manager would remove the copy at each
/// apply of the other status fields.
const COPY_MANAGER: &str = "servarr-operator/rule-record";

/// The copy of the record that the status of the app holds.
fn status_copy(app: &ServarrApp) -> Option<&str> {
    app.status.as_ref()?.cleanuparr_rule_record.as_deref()
}

/// Read the record. No ConfigMap and no copy means that the operator made no rule yet.
pub(super) async fn read(client: &Client, app: &ServarrApp) -> Result<RuleOwnership, Failure> {
    let ns = common::app_namespace(app);
    let name = common::child_name(app, RULE_MAP);
    let fail = |what: String| failure("ReadFailed", format!("read the rule record: {what}"));
    // An absent map gives an empty list, not an error.
    let maps = Api::<ConfigMap>::namespaced(client.clone(), &ns)
        .list(&ListParams::default().fields(&format!("metadata.name={name}")))
        .await
        .map_err(|e| fail(crate::controller::kube_err_public_summary(&e).to_string()))?;
    let Some(map) = maps.items.into_iter().find(|m| m.name_any() == name) else {
        let Some(copy) = status_copy(app) else {
            return Ok(RuleOwnership::default());
        };
        let record = serde_json::from_str(copy).map_err(|e| {
            fail(format!(
                "the copy in the app status: {e}. Clear status.cleanuparrRuleRecord with a \
                 patch of the status. The operator then reports its earlier rules as yours"
            ))
        })?;
        info!(app = %app.name_any(), configmap = %name,
            "making the rule record again from the app status");
        write(client, app, &record).await?;
        return Ok(record);
    };
    let uid = app.uid();
    if !map
        .owner_references()
        .iter()
        .any(|o| Some(&o.uid) == uid.as_ref())
    {
        // A forced apply would take over a map that someone else made.
        return Err(failure(
            "ConfigurationRequired",
            format!("ConfigMap {name} exists and this app does not own it; delete or rename it"),
        ));
    }
    let data = map.data.unwrap_or_default();
    let after_delete = if status_copy(app).is_some() {
        "makes it again from the copy in the app status"
    } else {
        "reports its earlier rules as yours"
    };
    let repair = format!(
        "Repair the key `{RULE_KEY}`, or delete the ConfigMap. After a delete, the operator \
         {after_delete}"
    );
    let Some(text) = data.get(RULE_KEY) else {
        return Err(fail(format!("ConfigMap {name} has no record. {repair}")));
    };
    let record: RuleOwnership =
        serde_json::from_str(text).map_err(|e| fail(format!("ConfigMap {name}: {e}. {repair}")))?;
    // A record of a release with no copy gets one here. The ConfigMap is the record, so a
    // failed copy does not stop the rules.
    if let Err(failure) = write_copy(client, app, &record).await {
        warn!(app = %app.name_any(), ?failure, "cannot copy the rule record to the status");
    }
    Ok(record)
}

/// Save the copy of the record in the status of the app, when it differs from the copy there.
async fn write_copy(
    client: &Client,
    app: &ServarrApp,
    ownership: &RuleOwnership,
) -> Result<(), Failure> {
    let text = serde_json::to_string(&ownership.settled()).map_err(|e| {
        failure(
            "ApplyFailed",
            format!("save the copy of the rule record: {e}"),
        )
    })?;
    if status_copy(app) == Some(text.as_str()) {
        return Ok(());
    }
    let patch = serde_json::json!({
        "apiVersion": "servarr.dev/v1alpha1",
        "kind": "ServarrApp",
        "status": { "cleanuparrRuleRecord": text },
    });
    Api::<ServarrApp>::namespaced(client.clone(), &common::app_namespace(app))
        .patch_status(
            &app.name_any(),
            &PatchParams::apply(COPY_MANAGER).force(),
            &Patch::Apply(&patch),
        )
        .await
        .map(drop)
        .map_err(|e| {
            let what = crate::controller::kube_err_public_summary(&e);
            failure(
                "ApplyFailed",
                format!("save the copy of the rule record (upgrade servarr-crds with the operator): {what}"),
            )
        })
}

/// Save the record.
pub(super) async fn write(
    client: &Client,
    app: &ServarrApp,
    ownership: &RuleOwnership,
) -> Result<(), Failure> {
    let ns = common::app_namespace(app);
    let name = common::child_name(app, RULE_MAP);
    let fail = |what: String| failure("ApplyFailed", format!("save the rule record: {what}"));
    let text = serde_json::to_string(ownership).map_err(|e| fail(e.to_string()))?;
    let mut labels = common::labels(app);
    labels.insert(RECORD_LABEL.to_owned(), "true".to_owned());
    let map = ConfigMap {
        metadata: ObjectMeta {
            name: Some(name.clone()),
            namespace: Some(ns.clone()),
            labels: Some(labels),
            owner_references: Some(vec![common::owner_reference(app)]),
            ..Default::default()
        },
        data: Some(BTreeMap::from([(RULE_KEY.to_owned(), text)])),
        ..Default::default()
    };
    Api::<ConfigMap>::namespaced(client.clone(), &ns)
        .patch(
            &name,
            &PatchParams::apply(FIELD_MANAGER).force(),
            &Patch::Apply(&map),
        )
        .await
        .map_err(|e| fail(crate::controller::kube_err_public_summary(&e).to_string()))?;
    write_copy(client, app, ownership).await
}

#[cfg(test)]
#[path = "rule_ownership_tests.rs"]
mod tests;
