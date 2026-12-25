//! The rule record through one reconcile: read the lists, plan from the record, claim the
//! rules before they are made, and settle the record after the writes.

use std::collections::{BTreeMap, BTreeSet};

use kube::Client;
use serde_json::Value;
use servarr_api::{CleanuparrClient, RuleKind, SavedDownloadClient};
use servarr_crds::{CleanuparrConfig, ServarrApp};

use super::rule_ownership::{self, RuleOwnership, seeding_list};
use super::rule_retire::{self, Inputs};
use super::rule_sync::{self, QueueRuleState};
use super::rules::RuleOp;
use super::{Failure, Snapshot, Write, WriteKind, failure};

/// The rule record and the rule lists of this reconcile.
pub(super) struct Tracked {
    record: RuleOwnership,
    saved_record: RuleOwnership,
    /// Each section takes its list, so a failed read stops only that section.
    pub queue: Option<Result<QueueRuleState, Failure>>,
    pub seeding: Option<Result<BTreeMap<String, Value>, Failure>>,
    /// The writes that turn off the rules that left the spec.
    pub retire: Vec<Write>,
    /// The writes that a user rule of the same name forbids.
    pub blocked: BTreeSet<String>,
}

/// Read the record and the rule lists, and plan what the record decides.
pub(super) async fn prepare(
    client: &Client,
    app: &ServarrApp,
    api: &CleanuparrClient,
    cfg: &CleanuparrConfig,
    ids: &BTreeMap<String, String>,
    saved: &[SavedDownloadClient],
    snap: &Snapshot,
) -> Result<Tracked, Failure> {
    let mut record = rule_ownership::read(client, app).await?;
    let saved_record = record.clone();
    record.retain_clients(&saved.iter().map(|c| c.id.as_str()).collect());
    // A duplicate name fails the download section, which reports it.
    let matched = rule_sync::match_cleaner_refs(cfg, ids, saved)
        .map(|m| m.0)
        .unwrap_or_default();
    let queue = rule_sync::read_queue_state(api, cfg).await;
    let clients = seeding_clients(&matched, &record);
    let seeding = rule_sync::read_seeding_state(api, cfg, &matched, &clients).await;
    settle(&mut record, queue.as_ref().ok(), seeding.as_ref().ok(), cfg);
    let inputs = Inputs {
        cfg,
        ids: &matched,
        queue: queue.as_ref().ok(),
        seeding: seeding.as_ref().ok(),
        download: &snap.download,
    };
    let retire = rule_retire::retire(&inputs, &record)
        .into_iter()
        .map(|w| Write {
            name: w.name,
            kind: WriteKind::Rule(w.op),
        })
        .collect();
    let blocked = rule_retire::conflicts(&inputs, &record)
        .into_iter()
        .collect();
    Ok(Tracked {
        record,
        saved_record,
        queue: Some(queue),
        seeding: Some(seeding),
        retire,
        blocked,
    })
}

/// The download clients whose seeding rules the plan reads: named by the spec, or recorded.
pub(super) fn seeding_clients(
    matched: &BTreeMap<String, String>,
    record: &RuleOwnership,
) -> BTreeSet<String> {
    record
        .seeding_clients()
        .map(str::to_owned)
        .chain(matched.values().cloned())
        .collect()
}

fn settle(
    record: &mut RuleOwnership,
    queue: Option<&QueueRuleState>,
    seeding: Option<&BTreeMap<String, Value>>,
    cfg: &CleanuparrConfig,
) {
    // A cleaner that is off reads no list, and an unread list keeps its record.
    if let Some(queue) = queue.filter(|_| cfg.queue_cleaner_enabled) {
        record.settle("stall", &queue.stall);
        record.settle("slow", &queue.slow);
    }
    for (client, list) in seeding.into_iter().flatten() {
        record.settle(&seeding_list(client), list);
    }
}

impl Tracked {
    /// Take out the writes that a user rule forbids, and give one failure for each.
    pub(super) fn conflicts(&self, config: &mut Vec<Write>) -> Vec<Failure> {
        config.retain(|w| !self.blocked.contains(&w.name));
        self.blocked
            .iter()
            .map(|name| {
                failure(
                    "ConfigurationRequired",
                    format!(
                        "{name}: Cleanuparr has a rule with this name that the operator did not \
                         make. Rename the rule in the spec, or delete it in Cleanuparr"
                    ),
                )
            })
            .collect()
    }

    /// Record each rule that `writes` make, and save, before the first of them runs.
    pub(super) async fn claim(
        &mut self,
        client: &Client,
        app: &ServarrApp,
        writes: &[Write],
    ) -> Result<(), Failure> {
        let record = &mut self.record;
        for write in writes {
            let WriteKind::Rule(op) = &write.kind else {
                continue;
            };
            match op {
                RuleOp::Queue {
                    kind,
                    id: None,
                    body,
                } => {
                    let list = match kind {
                        RuleKind::Stall => "stall",
                        RuleKind::Slow => "slow",
                    };
                    claim_body(record, list, body);
                }
                RuleOp::Seeding {
                    client_id,
                    id: None,
                    body,
                } => claim_body(record, &seeding_list(client_id), body),
                RuleOp::DeadTorrent { client_id, .. } => {
                    record.claim_id("deadTorrent", client_id);
                }
                RuleOp::Unlinked { client_id, .. } => record.claim_id("unlinked", client_id),
                _ => {}
            }
        }
        self.save(client, app).await
    }

    /// Read the lists again, give each new rule its id, and save. Returns the record.
    pub(super) async fn settle_after_writes(
        &mut self,
        client: &Client,
        app: &ServarrApp,
        api: &CleanuparrClient,
        cfg: &CleanuparrConfig,
        matched: &BTreeMap<String, String>,
    ) -> Result<&RuleOwnership, Failure> {
        let queue = rule_sync::read_queue_state(api, cfg).await?;
        let clients = seeding_clients(matched, &self.record);
        let seeding = rule_sync::read_seeding_state(api, cfg, matched, &clients).await?;
        settle(&mut self.record, Some(&queue), Some(&seeding), cfg);
        self.save(client, app).await?;
        Ok(&self.record)
    }

    async fn save(&mut self, client: &Client, app: &ServarrApp) -> Result<(), Failure> {
        if self.record != self.saved_record {
            rule_ownership::write(client, app, &self.record).await?;
            self.saved_record = self.record.clone();
        }
        Ok(())
    }
}

fn claim_body(record: &mut RuleOwnership, list: &str, body: &Value) {
    if let Some(name) = body.get("name").and_then(Value::as_str) {
        record.claim_name(list, name);
    }
}
