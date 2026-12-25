//! The rule record through one reconcile: read the lists, plan from the record, claim the
//! rules before they are made, and settle the record after the writes.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use servarr_crds::CleanuparrConfig;

use super::rule_ownership::{self, RuleOwnership, seeding_list};
use super::rule_retire::{self, Inputs};
use super::rule_sync::{self, QueueRuleState};
use super::rules::RuleOp;
use super::{DOWNLOAD_CLEANER, Env, Failure, Found, QUEUE_CLEANER, Write, WriteKind, failure};

/// The rule record through one reconcile.
pub(super) struct Tracked {
    record: RuleOwnership,
    saved_record: RuleOwnership,
    /// The record was read and saved. Without it the operator writes no rule.
    usable: bool,
    /// Each `transmissionRef` of the spec that names one saved client.
    pub matched: BTreeMap<String, String>,
    /// The writes that a user rule of the same name forbids.
    blocked: BTreeSet<String>,
}

/// The rule lists for the sections, and the turn-off writes.
pub(super) struct Lists {
    pub queue: Result<QueueRuleState, Failure>,
    pub seeding: Result<BTreeMap<String, Value>, Failure>,
    /// The writes that turn off the rules that left the spec.
    pub retire: Vec<Write>,
}

/// Read the record and the rule lists, and plan what the record decides. A record that cannot
/// be read or saved fails the rule sections, and no other write.
pub(super) async fn prepare(env: &Env<'_>, found: &Found<'_>) -> (Tracked, Lists) {
    let mut tracked = Tracked {
        record: RuleOwnership::default(),
        saved_record: RuleOwnership::default(),
        usable: false,
        matched: BTreeMap::new(),
        blocked: BTreeSet::new(),
    };
    // A duplicate or unknown name fails the download section, which reports it.
    let lookup = rule_sync::match_cleaner_refs(env.cfg, &found.ids, &found.saved);
    tracked.matched = lookup.map(|m| m.0).unwrap_or_default();
    match tracked.plan(env, found).await {
        Ok(lists) => (tracked, lists),
        Err(f) => {
            // Both cleaners off drop the lists, so the log is then the only trace.
            tracing::warn!(reason = f.reason, message = %f.message, "No cleanup rule is written");
            let lists = Lists {
                queue: Err(failure(f.reason, f.message.clone())),
                seeding: Err(f),
                retire: Vec::new(),
            };
            (tracked, lists)
        }
    }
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
    async fn plan(&mut self, env: &Env<'_>, found: &Found<'_>) -> Result<Lists, Failure> {
        let cfg = env.cfg;
        self.record = rule_ownership::read(env.client, env.app).await?;
        self.saved_record = self.record.clone();
        let saved = found.saved.iter().map(|c| c.id.as_str()).collect();
        self.record.retain_clients(&saved);
        let (queue, seeding) = self.read_and_settle(env).await;
        // A claim of a rule that was never made must not wait for a later write to go.
        self.save(env).await?;
        self.usable = true;
        let inputs = Inputs {
            cfg,
            ids: &self.matched,
            queue: queue.as_ref().ok(),
            seeding: seeding.as_ref().ok(),
            download: &found.snap.download,
        };
        let retire = rule_retire::retire(&inputs, &self.record)
            .into_iter()
            .map(|w| Write {
                name: w.name,
                kind: WriteKind::Rule(w.op),
            })
            .collect();
        self.blocked = rule_retire::conflicts(&inputs, &self.record);
        for (list, client) in rule_retire::released(&inputs, &self.record) {
            self.record.forget(list, &client);
        }
        self.save(env).await?;
        Ok(Lists {
            queue,
            seeding,
            retire,
        })
    }

    pub(super) fn record(&self) -> &RuleOwnership {
        &self.record
    }

    /// Take out the writes that a user rule forbids. Returns one failure for each, and the
    /// cleaners that must stay off because a rule of the spec is missing.
    pub(super) fn conflicts(&self, config: &mut Vec<Write>) -> (BTreeSet<&str>, Vec<Failure>) {
        config.retain(|w| !self.blocked.contains(&w.name));
        let held = self
            .blocked
            .iter()
            .map(|name| {
                if name.starts_with("seedingRule/") {
                    DOWNLOAD_CLEANER
                } else {
                    QUEUE_CLEANER
                }
            })
            .collect();
        let failures = self
            .blocked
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
            .collect();
        (held, failures)
    }

    async fn read_and_settle(
        &mut self,
        env: &Env<'_>,
    ) -> (
        Result<QueueRuleState, Failure>,
        Result<BTreeMap<String, Value>, Failure>,
    ) {
        let queue = rule_sync::read_queue_state(env.api, env.cfg).await;
        let clients = seeding_clients(&self.matched, &self.record);
        let seeding =
            rule_sync::read_seeding_state(env.api, env.cfg, &self.matched, &clients).await;
        // A list that was not read keeps its record and its pending names.
        settle(
            &mut self.record,
            queue.as_ref().ok(),
            seeding.as_ref().ok(),
            env.cfg,
        );
        (queue, seeding)
    }

    /// Record each rule that `writes` make, and with `entries` each client entry of the spec,
    /// and save before the first write runs.
    pub(super) async fn claim(
        &mut self,
        env: &Env<'_>,
        writes: &[Write],
        entries: bool,
    ) -> Result<(), Failure> {
        if !self.usable {
            return Ok(());
        }
        for write in writes {
            match &write.kind {
                WriteKind::Rule(RuleOp::Queue {
                    kind,
                    id: None,
                    body,
                }) => claim_body(&mut self.record, kind.route(), body),
                WriteKind::Rule(RuleOp::Seeding {
                    client_id,
                    id: None,
                    body,
                }) => claim_body(&mut self.record, &seeding_list(client_id), body),
                _ => {}
            }
        }
        if entries {
            self.claim_client_entries(env.cfg);
        }
        self.save(env).await
    }

    /// The spec entry of a client takes over its dead-torrent and unlinked settings, also when
    /// Cleanuparr already holds them and no write is planned.
    fn claim_client_entries(&mut self, cfg: &CleanuparrConfig) {
        if !cfg.download_cleaner_enabled {
            return;
        }
        let cleaner = &cfg.download_cleaner;
        let dead = cleaner.dead_torrents.iter().map(|r| &r.transmission_ref);
        let unlinked = cleaner.unlinked.iter().map(|r| &r.transmission_ref);
        for client in dead.filter_map(|r| self.matched.get(r)) {
            self.record.claim_id("deadTorrent", client);
        }
        for client in unlinked.filter_map(|r| self.matched.get(r)) {
            self.record.claim_id("unlinked", client);
        }
    }

    /// Read the lists again, give each new rule its id, and save. Returns each cleaner that
    /// must stay off, with the reason.
    pub(super) async fn settle_after_writes(
        &mut self,
        env: &Env<'_>,
    ) -> Vec<(&'static str, Failure)> {
        if !self.usable {
            return Vec::new();
        }
        let (queue, seeding) = self.read_and_settle(env).await;
        let mut held = Vec::new();
        if let Err(f) = queue {
            held.push((QUEUE_CLEANER, f));
        }
        if let Err(f) = seeding {
            held.push((DOWNLOAD_CLEANER, f));
        }
        if let Err(f) = self.save(env).await {
            let copy = failure(f.reason, f.message.clone());
            held.extend([(QUEUE_CLEANER, f), (DOWNLOAD_CLEANER, copy)]);
        }
        held
    }

    async fn save(&mut self, env: &Env<'_>) -> Result<(), Failure> {
        if self.record != self.saved_record {
            rule_ownership::write(env.client, env.app, &self.record).await?;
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
