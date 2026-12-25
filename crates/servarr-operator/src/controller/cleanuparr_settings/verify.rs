//! The readback after the Cleanuparr settings writes.

use servarr_api::CleanuparrClient;
use servarr_crds::CleanuparrConfig;

use std::collections::BTreeMap;

use super::rule_ownership::RuleOwnership;
use super::rule_retire::{self, Inputs};
use super::{Failure, Target, failure, plan, read_snapshot, rule_sync, rules, tracked};

/// Read the settings again and report configured against effective state.
pub(super) async fn verify(
    api: &CleanuparrClient,
    cfg: &CleanuparrConfig,
    targets: &[Target<'_>],
    ids: &BTreeMap<String, String>,
    record: &RuleOwnership,
) -> Result<String, Failure> {
    let snap = read_snapshot(api).await?;
    // A blocker that is on counts as on, whatever list it holds. A blocker that the spec turns
    // on must also hold the list of the spec.
    let blocker_on = plan::is_enabled(&snap.malware);
    let effective_blocker = blocker_on
        && (!cfg.content_blocker_enabled || plan::has_blocklist(&snap.malware, &cfg.blocklist_url));
    let mut rows = vec![
        (
            "queueCleaner",
            cfg.queue_cleaner_enabled,
            plan::is_enabled(&snap.queue),
        ),
        (
            "downloadCleaner",
            cfg.download_cleaner_enabled,
            plan::is_enabled(&snap.download),
        ),
        (
            "contentBlocker",
            cfg.content_blocker_enabled,
            effective_blocker,
        ),
    ];
    if !targets.is_empty() {
        let on = targets
            .iter()
            .filter(|t| {
                t.client_id
                    .as_deref()
                    .and_then(|id| plan::existing_orphaned(&snap.download, id))
                    .is_some_and(plan::is_enabled)
            })
            .count();
        // One scan that is on is enough to count as on when the spec turns the scans off.
        let effective = if cfg.orphaned_files_enabled {
            on == targets.len()
        } else {
            on > 0
        };
        rows.push(("orphanedFiles", cfg.orphaned_files_enabled, effective));
    }
    let drift = rows
        .iter()
        .any(|(_, configured, effective)| configured != effective);
    let mut summary = rows
        .iter()
        .map(|(name, configured, effective)| {
            format!(
                "{name}: configured {}, effective {}",
                onoff(*configured),
                onoff(*effective)
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    // An entry with no matching client cannot be turned off, so the summary names it.
    let unmatched = targets.iter().filter(|t| t.client_id.is_none()).count();
    if unmatched > 0 {
        summary.push_str(&format!(
            "; {unmatched} orphanedFiles entries match no download client"
        ));
    }
    // The plan that the rules would need now must be empty, or Cleanuparr does not hold them.
    let queue_state = rule_sync::read_queue_state(api, cfg).await?;
    let clients = tracked::seeding_clients(ids, record);
    let seeding = rule_sync::read_seeding_state(api, cfg, ids, &clients).await?;
    let retired = rule_retire::retire(
        &Inputs {
            cfg,
            ids,
            queue: Some(&queue_state),
            seeding: Some(&seeding),
            download: &snap.download,
        },
        record,
    );
    let retired: Vec<String> = retired.into_iter().map(|w| w.name).collect();
    let state = rules::RuleState {
        stall: queue_state.stall,
        slow: queue_state.slow,
        seeding,
        arr: queue_state.arr,
    };
    let mut gap = rule_sync::gap(cfg, ids, &state, &snap);
    gap.extend(retired);
    if !gap.is_empty() {
        return Err(failure(
            "ReadbackMismatch",
            format!(
                "Cleanuparr does not hold these cleanup rules after the write: {}",
                gap.join(", ")
            ),
        ));
    }
    if drift {
        return Err(failure(
            "ReadbackMismatch",
            format!("Cleanuparr does not hold the settings after the write ({summary})"),
        ));
    }
    Ok(summary)
}

fn onoff(flag: bool) -> &'static str {
    if flag { "on" } else { "off" }
}
