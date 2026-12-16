//! The I/O around the cleanup rules: which clients they name, what Cleanuparr holds, and how a
//! write reaches it. The plan itself is in `rules`.

use std::collections::{BTreeMap, BTreeSet};

use kube::Client;
use servarr_api::{CleanuparrClient, SavedDownloadClient};
use servarr_crds::{CleanuparrConfig, ServarrApp};
use servarr_resources::common;

use super::rules::{self, RuleOp, RuleState};
use super::{Failure, Snapshot, TRANSMISSION, failure};
use crate::controller::cleanuparr_downloads::read_ids;

const ARR_KINDS: [&str; 3] = ["sonarr", "radarr", "lidarr"];

/// Every `transmissionRef` of the spec: scans, seeding rules, dead-torrent, and unlinked rules.
fn spec_refs(cfg: &CleanuparrConfig) -> BTreeSet<&str> {
    let cleaner = &cfg.download_cleaner;
    cfg.orphaned_files
        .iter()
        .map(|e| e.transmission_ref.as_str())
        .chain(
            cleaner
                .seeding_rules
                .iter()
                .map(|r| r.transmission_ref.as_str()),
        )
        .chain(
            cleaner
                .dead_torrents
                .iter()
                .map(|r| r.transmission_ref.as_str()),
        )
        .chain(cleaner.unlinked.iter().map(|r| r.transmission_ref.as_str()))
        .collect()
}

/// Match each reference of the spec to a saved Transmission download client.
/// The value is `None` for a reference that matches no client.
pub(super) async fn resolve_refs(
    client: &Client,
    app: &ServarrApp,
    cfg: &CleanuparrConfig,
    saved: &[SavedDownloadClient],
) -> Result<BTreeMap<String, Option<String>>, Failure> {
    let refs = spec_refs(cfg);
    if refs.is_empty() {
        return Ok(BTreeMap::new());
    }
    let map = common::child_name(app, "download-clients");
    let ids = read_ids(client, app, &map)
        .await
        .map_err(|m| failure("ReadFailed", m.to_string()))?;
    refs.into_iter()
        .map(|name| Ok((name.to_owned(), find_client(&ids, saved, name)?)))
        .collect()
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

/// The references of the cleaner rules that match no client. Empty when the download cleaner is off.
pub(super) fn unmatched_rule_refs(
    cfg: &CleanuparrConfig,
    refs: &BTreeMap<String, Option<String>>,
) -> Vec<String> {
    if !cfg.download_cleaner_enabled {
        return Vec::new();
    }
    let cleaner = &cfg.download_cleaner;
    let used: BTreeSet<&str> = cleaner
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
        .collect();
    used.into_iter()
        .filter(|name| refs.get(*name).is_none_or(Option::is_none))
        .map(|name| format!("{name}: no saved Transmission download client with this name"))
        .collect()
}

/// The reference to client id map of the references that matched.
pub(super) fn matched_ids(refs: &BTreeMap<String, Option<String>>) -> BTreeMap<String, String> {
    refs.iter()
        .filter_map(|(name, id)| id.clone().map(|id| (name.clone(), id)))
        .collect()
}

/// Read the rule lists that the spec needs. A list that the spec does not need is left unread.
pub(super) async fn read_rule_state(
    api: &CleanuparrClient,
    cfg: &CleanuparrConfig,
    ids: &BTreeMap<String, String>,
) -> Result<RuleState, Failure> {
    let read_err = |what: &str, e: servarr_api::ApiError| {
        failure("ReadFailed", format!("read {what}: {}", e.log_summary()))
    };
    let mut state = RuleState {
        stall: serde_json::json!([]),
        slow: serde_json::json!([]),
        seeding: BTreeMap::new(),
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
                    .map_err(|e| read_err("the Arr config", e))?;
                state.arr.insert(kind.to_owned(), doc);
            }
        }
    }
    if cfg.download_cleaner_enabled {
        for rule in &cfg.download_cleaner.seeding_rules {
            let Some(id) = ids.get(&rule.transmission_ref) else {
                continue;
            };
            if state.seeding.contains_key(id) {
                continue;
            }
            let list = api
                .read_seeding_rules(id)
                .await
                .map_err(|e| read_err("the seeding rules", e))?;
            require_array("the seeding rules", &list)?;
            state.seeding.insert(id.clone(), list);
        }
    }
    debug_assert!(state.arr.keys().all(|k| ARR_KINDS.contains(&k.as_str())));
    Ok(state)
}

/// A rule list that is not an array would hide every rule, so the operator would make a copy of
/// each rule on each run.
fn require_array(what: &str, list: &serde_json::Value) -> Result<(), Failure> {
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
    state: &RuleState,
    snap: &Snapshot,
) -> Vec<String> {
    let mut names: Vec<String> = rules::plan(cfg, ids, state, &snap.download)
        .into_iter()
        .map(|w| w.name)
        .collect();
    if cfg.queue_cleaner_enabled && rules::queue_document(&snap.queue, &cfg.queue_cleaner).is_some()
    {
        names.push("queueCleaner settings".into());
    }
    names
}
