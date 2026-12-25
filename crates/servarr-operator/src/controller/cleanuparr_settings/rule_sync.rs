//! The I/O around the cleanup rules: which clients they name, what Cleanuparr holds, and how a
//! write reaches it. The plan itself is in `rules`.

use std::collections::{BTreeMap, BTreeSet};

use kube::Client;
use serde_json::{Value, json};
use servarr_api::{CleanuparrClient, SavedDownloadClient};
use servarr_crds::{CleanuparrConfig, ServarrApp};
use servarr_resources::common;

use super::queue_doc;
use super::rules::{self, RuleOp};
use super::{Failure, Snapshot, TRANSMISSION, Target, failure, plan};
use crate::controller::cleanuparr_downloads::read_ids;

const ARR_KINDS: [&str; 3] = ["sonarr", "radarr", "lidarr"];

/// The rule state of the queue cleaner: the stall and slow lists, and the Arr config of each kind.
pub(super) struct QueueRuleState {
    pub stall: Value,
    pub slow: Value,
    /// The config document of each Arr kind.
    pub arr: BTreeMap<String, Value>,
}

/// Read the download client ids from the ConfigMap that the operator keeps.
pub(super) async fn read_client_ids(
    client: &Client,
    app: &ServarrApp,
) -> Result<BTreeMap<String, String>, Failure> {
    let map = common::child_name(app, "download-clients");
    read_ids(client, app, &map)
        .await
        .map_err(|m| failure("ReadFailed", m.to_string()))
}

/// The id of the saved Transmission client that a reference names. Two clients with one name
/// are an error, because a write to the wrong one changes what Cleanuparr deletes.
pub(super) fn find_client(
    ids: &BTreeMap<String, String>,
    saved: &[SavedDownloadClient],
    name: &str,
) -> Result<Option<String>, Failure> {
    let transmission = |c: &&SavedDownloadClient| c.type_name == TRANSMISSION;
    if let Some(id) = ids.get(name)
        && let Some(found) = saved.iter().filter(transmission).find(|c| &c.id == id)
    {
        return Ok(Some(found.id.clone()));
    }
    let mut named = saved.iter().filter(transmission).filter(|c| c.name == name);
    match (named.next(), named.next()) {
        (Some(_), Some(_)) => Err(failure(
            "ConfigurationRequired",
            format!("{name}: more than one saved Transmission download client has this name"),
        )),
        (Some(found), None) => Ok(Some(found.id.clone())),
        (None, _) => Ok(None),
    }
}

/// Match each `orphanedFiles` entry to its saved Transmission download client.
/// A duplicate name gives `None`, and the orphaned section reports it (#981).
pub(super) fn resolve_targets<'a>(
    cfg: &'a CleanuparrConfig,
    ids: &std::collections::BTreeMap<String, String>,
    saved: &[SavedDownloadClient],
    snap: &Snapshot,
) -> Vec<Target<'a>> {
    cfg.orphaned_files
        .iter()
        .map(|entry| {
            let (client_id, client_failure) = match find_client(ids, saved, &entry.transmission_ref)
            {
                Ok(id) => (id, None),
                Err(f) => (None, Some(f)),
            };
            let existing = client_id
                .as_deref()
                .and_then(|id| plan::existing_orphaned(&snap.download, id))
                .cloned();
            Target {
                entry,
                client_id,
                client_failure,
                existing,
            }
        })
        .collect()
}

/// The client ID of each cleaner ref, and one message for each ref with no client.
///
/// The apply step and the readback both use this map, so they cover the same clients.
pub(super) fn match_cleaner_refs(
    cfg: &CleanuparrConfig,
    ids: &BTreeMap<String, String>,
    saved: &[SavedDownloadClient],
) -> Result<(BTreeMap<String, String>, Vec<String>), Failure> {
    let mut matched = BTreeMap::new();
    let mut unmatched = Vec::new();
    for name in cleaner_refs(cfg) {
        match find_client(ids, saved, name)? {
            Some(id) => {
                matched.insert(name.to_owned(), id);
            }
            None => unmatched.push(format!(
                "{name}: no saved Transmission download client with this name"
            )),
        }
    }
    Ok((matched, unmatched))
}

/// Every `transmissionRef` that the download cleaner rules use: seeding, dead-torrent, unlinked.
pub(super) fn cleaner_refs(cfg: &CleanuparrConfig) -> BTreeSet<&str> {
    let cleaner = &cfg.download_cleaner;
    cleaner
        .seeding_rules
        .iter()
        .map(|r| r.transmission_ref.as_str())
        .chain(
            cleaner
                .dead_torrents
                .iter()
                .map(|r| r.transmission_ref.as_str()),
        )
        .chain(cleaner.unlinked.iter().map(|r| r.transmission_ref.as_str()))
        .collect()
}

/// Read the queue rule lists that the spec needs: stall, slow, and the Arr config of each kind.
pub(super) async fn read_queue_state(
    api: &CleanuparrClient,
    cfg: &CleanuparrConfig,
) -> Result<QueueRuleState, Failure> {
    let read_err = |what: &str, e: servarr_api::ApiError| {
        failure("ReadFailed", format!("read {what}: {}", e.log_summary()))
    };
    let mut state = QueueRuleState {
        stall: json!([]),
        slow: json!([]),
        arr: BTreeMap::new(),
    };
    if cfg.queue_cleaner_enabled {
        state.stall = api
            .read_queue_rules(servarr_api::RuleKind::Stall)
            .await
            .map_err(|e| read_err("the stall rules", e))?;
        require_array("the stall rules", &state.stall)?;
        state.slow = api
            .read_queue_rules(servarr_api::RuleKind::Slow)
            .await
            .map_err(|e| read_err("the slow rules", e))?;
        require_array("the slow rules", &state.slow)?;
        let strikes = &cfg.arr_failed_import_max_strikes;
        for (kind, set) in [
            ("sonarr", strikes.sonarr),
            ("radarr", strikes.radarr),
            ("lidarr", strikes.lidarr),
        ] {
            if set.is_some() {
                let doc = api
                    .read_arr_config(kind)
                    .await
                    .map_err(|e| read_err(&format!("the {kind} Arr config"), e))?;
                state.arr.insert(kind.to_owned(), doc);
            }
        }
    }
    debug_assert!(state.arr.keys().all(|k| ARR_KINDS.contains(&k.as_str())));
    Ok(state)
}

/// Read the seeding rules of each download client in `clients`, and of each client that a
/// seeding rule of the spec names in `ids`.
pub(super) async fn read_seeding_state(
    api: &CleanuparrClient,
    cfg: &CleanuparrConfig,
    ids: &BTreeMap<String, String>,
    clients: &BTreeSet<String>,
) -> Result<BTreeMap<String, Value>, Failure> {
    let read_err = |what: &str, e: servarr_api::ApiError| {
        failure("ReadFailed", format!("read {what}: {}", e.log_summary()))
    };
    let mut seeding = BTreeMap::new();
    if cfg.download_cleaner_enabled {
        let named = cfg
            .download_cleaner
            .seeding_rules
            .iter()
            .filter_map(|rule| ids.get(&rule.transmission_ref));
        for id in named.chain(clients) {
            if seeding.contains_key(id) {
                continue;
            }
            let list = api
                .read_seeding_rules(id)
                .await
                .map_err(|e| read_err("the seeding rules", e))?;
            require_array("the seeding rules", &list)?;
            seeding.insert(id.clone(), list);
        }
    }
    Ok(seeding)
}

/// A rule list that is not an array would hide every rule, so the operator would make a copy of
/// each rule on each run.
fn require_array(what: &str, list: &Value) -> Result<(), Failure> {
    if list.is_array() {
        Ok(())
    } else {
        Err(failure(
            "ReadFailed",
            format!("read {what}: Cleanuparr did not answer with a list"),
        ))
    }
}

/// Send one rule write to Cleanuparr.
pub(super) async fn send(api: &CleanuparrClient, op: &RuleOp) -> Result<(), servarr_api::ApiError> {
    match op {
        RuleOp::Queue {
            kind,
            id: None,
            body,
        } => api.create_queue_rule(*kind, body).await,
        RuleOp::Queue {
            kind,
            id: Some(id),
            body,
        } => api.update_queue_rule(*kind, id, body).await,
        RuleOp::Seeding {
            client_id,
            id: None,
            body,
        } => api.create_seeding_rule(client_id, body).await,
        RuleOp::Seeding {
            id: Some(id), body, ..
        } => api.update_seeding_rule(id, body).await,
        RuleOp::DeadTorrent { client_id, body } => api.write_dead_torrent(client_id, body).await,
        RuleOp::Unlinked { client_id, body } => api.write_unlinked(client_id, body).await,
        RuleOp::Arr { kind, body } => api.write_arr_config(kind, body).await,
        RuleOp::Unwritable { reason } => Err(servarr_api::ApiError::OperationFailed {
            message: reason.clone(),
        }),
    }
}

/// The names of the rule changes that Cleanuparr does not hold yet.
pub(super) fn gap(
    cfg: &CleanuparrConfig,
    ids: &BTreeMap<String, String>,
    state: &rules::RuleState,
    snap: &Snapshot,
) -> Vec<String> {
    let mut names: Vec<String> = rules::plan(cfg, ids, state, &snap.download)
        .into_iter()
        .map(|w| w.name)
        .collect();
    if cfg.queue_cleaner_enabled
        && queue_doc::queue_document(&snap.queue, &cfg.queue_cleaner).is_some()
    {
        names.push("queueCleaner settings".into());
    }
    names
}
