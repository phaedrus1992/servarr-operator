//! Pure planning from the rule record: which user rules collide with the spec, and which rules
//! of the operator left it. Nothing here does I/O.
//!
//! Design: docs/designs/971-cleanuparr-cleanup-rules-in-the-crd-with-sane-defaults.md

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use servarr_api::RuleKind;
use servarr_crds::CleanuparrConfig;

use super::rule_ownership::{RuleOwnership, fold, queue_label, seeding_label, seeding_list};
use super::rule_sync::QueueRuleState;
use super::rules::{RuleOp, RuleWrite};

/// Cleanuparr has no `enabled` field on a Transmission seeding rule. A rule with only this
/// category matches no torrent.
const DISABLED_CATEGORY: &str = "servarr-operator-disabled";

/// What the plan reads, and the download clients that the spec names.
pub(super) struct Inputs<'a> {
    pub cfg: &'a CleanuparrConfig,
    /// Each resolved `transmissionRef` with its download client id.
    pub ids: &'a BTreeMap<String, String>,
    /// Every cleaner ref of the spec is in `ids`. Without this, a client that `ids` does not
    /// name is not known to have left the spec.
    pub complete: bool,
    pub queue: Option<&'a QueueRuleState>,
    pub seeding: Option<&'a BTreeMap<String, Value>>,
    pub download: &'a Value,
}

/// The names of the spec rules that a rule of someone else already holds.
pub(super) fn conflicts(inputs: &Inputs<'_>, record: &RuleOwnership) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut check = |list: &str, rules: Option<&Value>, name: &str, label: String| {
        // Cleanuparr allows two seeding rules with one name, and the write goes to the first.
        let theirs = entries(rules)
            .filter(|r| name_of(r).is_some_and(|n| fold(n) == fold(name)))
            .any(|r| !id_of(r).is_some_and(|id| record.owns(list, id)));
        if theirs {
            found.insert(label);
        }
    };
    if let Some(queue) = inputs.queue.filter(|_| inputs.cfg.queue_cleaner_enabled) {
        for rule in inputs.cfg.queue_cleaner.stall_rules_or_default() {
            let label = queue_label(RuleKind::Stall, &rule.name);
            check("stall", Some(&queue.stall), &rule.name, label);
        }
        for rule in inputs.cfg.queue_cleaner.slow_rules_or_default() {
            let label = queue_label(RuleKind::Slow, &rule.name);
            check("slow", Some(&queue.slow), &rule.name, label);
        }
    }
    if let Some(seeding) = inputs
        .seeding
        .filter(|_| inputs.cfg.download_cleaner_enabled)
    {
        for rule in &inputs.cfg.download_cleaner.seeding_rules {
            let Some(client) = inputs.ids.get(&rule.transmission_ref) else {
                continue;
            };
            let label = seeding_label(&rule.transmission_ref, &rule.name);
            check(
                &seeding_list(client),
                seeding.get(client),
                &rule.name,
                label,
            );
        }
    }
    found
}

/// The writes that turn off each rule of the operator that left the spec. A cleaner that the
/// spec turns off runs no rule, so it gets no write.
pub(super) fn retire(inputs: &Inputs<'_>, record: &RuleOwnership) -> Vec<RuleWrite> {
    let mut writes = Vec::new();
    let cfg = inputs.cfg;
    if let Some(queue) = inputs.queue.filter(|_| cfg.queue_cleaner_enabled) {
        let stall = cfg.queue_cleaner.stall_rules_or_default();
        let kept = lower(stall.iter().map(|r| r.name.as_str()));
        retire_queue(RuleKind::Stall, &queue.stall, &kept, record, &mut writes);
        let slow = cfg.queue_cleaner.slow_rules_or_default();
        let kept = lower(slow.iter().map(|r| r.name.as_str()));
        retire_queue(RuleKind::Slow, &queue.slow, &kept, record, &mut writes);
    }
    if cfg.download_cleaner_enabled && inputs.complete {
        for (client, list) in inputs.seeding.into_iter().flatten() {
            retire_seeding(inputs, client, list, record, &mut writes);
        }
        retire_client_configs(inputs, record, &mut writes);
    }
    writes
}

fn retire_queue(
    kind: RuleKind,
    list: &Value,
    kept: &BTreeSet<String>,
    record: &RuleOwnership,
    writes: &mut Vec<RuleWrite>,
) {
    let key = match kind {
        RuleKind::Stall => "stall",
        RuleKind::Slow => "slow",
    };
    for (id, name, rule) in left_the_spec(list, key, kept, record) {
        if rule.get("enabled") == Some(&Value::Bool(false)) {
            continue;
        }
        writes.push(RuleWrite {
            name: queue_label(kind, name),
            op: RuleOp::Queue {
                kind,
                id: Some(id.to_owned()),
                body: changed(rule, [("enabled", json!(false))]),
            },
        });
    }
}

fn retire_seeding(
    inputs: &Inputs<'_>,
    client: &str,
    list: &Value,
    record: &RuleOwnership,
    writes: &mut Vec<RuleWrite>,
) {
    let kept = lower(
        inputs
            .cfg
            .download_cleaner
            .seeding_rules
            .iter()
            .filter(|r| inputs.ids.get(&r.transmission_ref).map(String::as_str) == Some(client))
            .map(|r| r.name.as_str()),
    );
    let disabled = json!([DISABLED_CATEGORY]);
    for (id, name, rule) in left_the_spec(list, &seeding_list(client), &kept, record) {
        let off = rule.get("categories") == Some(&disabled)
            && rule.get("deleteSourceFiles") == Some(&Value::Bool(false));
        if off {
            continue;
        }
        let body = changed(
            rule,
            [
                ("categories", disabled.clone()),
                ("deleteSourceFiles", json!(false)),
            ],
        );
        writes.push(RuleWrite {
            name: seeding_label(client, name),
            op: RuleOp::Seeding {
                client_id: client.to_owned(),
                id: Some(id.to_owned()),
                body,
            },
        });
    }
}

/// The dead-torrent and unlinked settings of each client that the spec no longer names.
fn retire_client_configs(inputs: &Inputs<'_>, record: &RuleOwnership, writes: &mut Vec<RuleWrite>) {
    let cleaner = &inputs.cfg.download_cleaner;
    let dead: Vec<&str> = cleaner
        .dead_torrents
        .iter()
        .map(|r| r.transmission_ref.as_str())
        .collect();
    let unlinked: Vec<&str> = cleaner
        .unlinked
        .iter()
        .map(|r| r.transmission_ref.as_str())
        .collect();
    for (list, field, refs, keys) in [
        ("deadTorrent", "deadTorrentConfig", dead, DEAD_KEYS),
        ("unlinked", "unlinkedConfig", unlinked, UNLINKED_KEYS),
    ] {
        let kept: BTreeSet<&str> = refs
            .iter()
            .filter_map(|r| inputs.ids.get(*r).map(String::as_str))
            .collect();
        for client in record.ids(list).filter(|c| !kept.contains(c)) {
            let Some(current) = client_config(inputs.download, client, field)
                .filter(|c| c.get("enabled") == Some(&Value::Bool(true)))
            else {
                continue;
            };
            let mut body: serde_json::Map<String, Value> = keys
                .iter()
                .filter_map(|k| Some(((*k).to_owned(), current.get(*k)?.clone())))
                .filter(|(_, v)| !v.is_null())
                .collect();
            body.insert("enabled".into(), json!(false));
            let client_id = client.to_owned();
            let body = Value::Object(body);
            let op = if list == "deadTorrent" {
                RuleOp::DeadTorrent { client_id, body }
            } else {
                RuleOp::Unlinked { client_id, body }
            };
            writes.push(RuleWrite {
                name: format!("{list}/{client}"),
                op,
            });
        }
    }
}

const DEAD_KEYS: &[&str] = &["targetCategory", "useTag", "maxStrikes", "categories"];
const UNLINKED_KEYS: &[&str] = &["targetCategory", "useTag", "ignoredRootDirs", "categories"];

/// One field of one client entry of the download cleaner document.
pub(super) fn client_config<'a>(
    download: &'a Value,
    client: &str,
    field: &str,
) -> Option<&'a Value> {
    download
        .get("clients")?
        .as_array()?
        .iter()
        .find(|c| c.get("downloadClientId").and_then(Value::as_str) == Some(client))?
        .get(field)
}

/// The rules of the operator in `list` whose names the spec no longer holds.
fn left_the_spec<'a>(
    list: &'a Value,
    key: &str,
    kept: &BTreeSet<String>,
    record: &RuleOwnership,
) -> Vec<(&'a str, &'a str, &'a Value)> {
    entries(Some(list))
        .filter_map(|r| Some((id_of(r)?, name_of(r)?, r)))
        .filter(|(id, name, _)| record.owns(key, id) && !kept.contains(&fold(name)))
        .collect()
}

/// The rule as Cleanuparr returned it with `fields` changed. The `PUT` replaces the whole rule.
fn changed<const N: usize>(rule: &Value, fields: [(&str, Value); N]) -> Value {
    let mut body = rule.as_object().cloned().unwrap_or_default();
    body.remove("id");
    body.retain(|_, v| !v.is_null());
    body.extend(fields.map(|(k, v)| (k.to_owned(), v)));
    Value::Object(body)
}

fn entries(list: Option<&Value>) -> impl Iterator<Item = &Value> {
    list.and_then(Value::as_array).into_iter().flatten()
}

fn id_of(rule: &Value) -> Option<&str> {
    rule.get("id").and_then(Value::as_str)
}

fn name_of(rule: &Value) -> Option<&str> {
    rule.get("name").and_then(Value::as_str)
}

fn lower<'a>(names: impl Iterator<Item = &'a str>) -> BTreeSet<String> {
    names.map(fold).collect()
}

#[cfg(test)]
#[path = "rule_retire_tests.rs"]
mod tests;
