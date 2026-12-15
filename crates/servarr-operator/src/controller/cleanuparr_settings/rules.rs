//! Pure planning of the Cleanuparr cleanup rules. Nothing here does I/O.
//!
//! Design: docs/designs/971-cleanuparr-cleanup-rules-in-the-crd-with-sane-defaults.md

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use servarr_api::RuleKind;
use servarr_crds::{
    CleanuparrConfig, CleanuparrPatternMode, CleanuparrPrivacy, CleanuparrQueueCleaner,
};

/// The rule state of Cleanuparr that the plan reads.
pub(super) struct RuleState {
    pub stall: Value,
    pub slow: Value,
    /// The seeding rules of each download client, by client id.
    pub seeding: BTreeMap<String, Value>,
    /// The config document of each Arr kind.
    pub arr: BTreeMap<String, Value>,
}

/// A write to a rule route, with the name that a report uses for it.
pub(super) struct RuleWrite {
    pub name: String,
    pub op: RuleOp,
}

pub(super) enum RuleOp {
    Queue {
        kind: RuleKind,
        id: Option<String>,
        body: Value,
    },
    Seeding {
        client_id: String,
        id: Option<String>,
        body: Value,
    },
    DeadTorrent {
        client_id: String,
        body: Value,
    },
    /// A rule that differs, but Cleanuparr gave it no usable id. The write fails with `reason`.
    Unwritable {
        reason: String,
    },
    Unlinked {
        client_id: String,
        body: Value,
    },
    Arr {
        kind: String,
        body: Value,
    },
}

/// The enum value in the form that Cleanuparr already uses: a number or a name.
fn enum_like(existing: Option<&Value>, names: &[&str], name: &str) -> Value {
    match (existing, names.iter().position(|n| *n == name)) {
        (Some(Value::Number(_)), Some(index)) => json!(index),
        _ => json!(name),
    }
}

/// Cleanuparr may keep a privacy type as a number, as it may for a pattern mode.
const PRIVACY_NAMES: [&str; 3] = ["Public", "Private", "Both"];

fn privacy_name(privacy: CleanuparrPrivacy) -> &'static str {
    match privacy {
        CleanuparrPrivacy::Public => "Public",
        CleanuparrPrivacy::Private => "Private",
        CleanuparrPrivacy::Both => "Both",
    }
}

/// A copy of the queue cleaner document with the failed-import settings and the metadata strikes
/// of the spec. `None` when the document holds them.
pub(super) fn queue_document(doc: &Value, queue: &CleanuparrQueueCleaner) -> Option<Value> {
    let mut copy = doc.clone();
    let root = copy.as_object_mut()?;
    let failed = root
        .entry("failedImport")
        .or_insert_with(|| Value::Object(Map::new()));
    if !failed.is_object() {
        *failed = Value::Object(Map::new());
    }
    let fields = failed.as_object_mut()?;
    let spec = &queue.failed_import;
    let mode = match spec.pattern_mode {
        CleanuparrPatternMode::Exclude => "Exclude",
        CleanuparrPatternMode::Include => "Include",
    };
    let mode = enum_like(fields.get("patternMode"), &["Exclude", "Include"], mode);
    fields.insert("maxStrikes".into(), json!(spec.max_strikes));
    fields.insert("patternMode".into(), mode);
    fields.insert("patterns".into(), json!(spec.patterns));
    fields.insert("ignorePrivate".into(), json!(spec.ignore_private));
    fields.insert("deletePrivate".into(), json!(spec.delete_private));
    fields.insert(
        "skipIfNotFoundInClient".into(),
        json!(spec.skip_if_not_found_in_client),
    );
    root.insert(
        "downloadingMetadataMaxStrikes".into(),
        json!(queue.downloading_metadata_max_strikes),
    );
    (copy != *doc).then_some(copy)
}

/// `true` when Cleanuparr holds `want` for a field. An empty value equals a missing one.
fn same(existing: Option<&Value>, want: &Value) -> bool {
    let empty = |v: Option<&Value>| match v {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.is_empty(),
        Some(Value::Array(items)) => items.is_empty(),
        Some(_) => false,
    };
    if empty(Some(want)) {
        return empty(existing);
    }
    match (existing, want) {
        (Some(Value::Number(a)), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Some(a), b) => a == b,
        (None, _) => false,
    }
}

fn find_by_name<'a>(list: &'a Value, name: &str) -> Option<&'a Value> {
    list.as_array()?.iter().find(|rule| {
        rule.get("name")
            .and_then(Value::as_str)
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
    })
}

/// The write that brings one rule to the owned fields. `None` when it already holds them.
///
/// A rule that exists keeps the fields that the spec does not name. A null field is left out,
/// because Cleanuparr refuses a null for a field that is not nullable.
fn plan_rule(list: &Value, mut owned: Map<String, Value>) -> Option<Step> {
    let name = owned.get("name")?.as_str()?.to_owned();
    let Some(existing) = find_by_name(list, &name) else {
        owned.retain(|_, value| !value.is_null());
        return Some(Step::Write(None, Value::Object(owned)));
    };
    if let Some(privacy) = owned.get("privacyType").and_then(Value::as_str) {
        let value = enum_like(existing.get("privacyType"), &PRIVACY_NAMES, privacy);
        owned.insert("privacyType".into(), value);
    }
    // The rule was found by name, so the name does not count as a difference.
    let holds = owned
        .iter()
        .filter(|(key, _)| key.as_str() != "name")
        .all(|(key, want)| same(existing.get(key), want));
    if holds {
        return None;
    }
    let (Some(id), Some(fields)) = (
        existing.get("id").and_then(Value::as_str),
        existing.as_object(),
    ) else {
        return Some(Step::Broken(format!(
            "Cleanuparr returned the rule '{name}' with no usable id, so the operator cannot update it"
        )));
    };
    let mut body = fields.clone();
    body.remove("id");
    body.extend(owned);
    body.retain(|_, value| !value.is_null());
    Some(Step::Write(Some(id.to_owned()), Value::Object(body)))
}

/// What one rule needs.
enum Step {
    Write(Option<String>, Value),
    Broken(String),
}

fn object(pairs: Vec<(&str, Value)>) -> Map<String, Value> {
    pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

fn queue_writes(queue: &CleanuparrQueueCleaner, state: &RuleState, writes: &mut Vec<RuleWrite>) {
    for rule in queue.stall_rules_or_default() {
        let owned = object(vec![
            ("name", json!(rule.name)),
            ("enabled", json!(true)),
            ("maxStrikes", json!(rule.max_strikes)),
            ("privacyType", json!(privacy_name(rule.privacy_type))),
            (
                "minCompletionPercentage",
                json!(rule.min_completion_percentage),
            ),
            (
                "maxCompletionPercentage",
                json!(rule.max_completion_percentage),
            ),
            (
                "resetStrikesOnProgress",
                json!(rule.reset_strikes_on_progress),
            ),
            ("minimumProgress", json!(rule.minimum_progress)),
        ]);
        push_queue(RuleKind::Stall, &state.stall, &rule.name, owned, writes);
    }
    for rule in queue.slow_rules_or_default() {
        let owned = object(vec![
            ("name", json!(rule.name)),
            ("enabled", json!(true)),
            ("maxStrikes", json!(rule.max_strikes)),
            ("privacyType", json!(privacy_name(rule.privacy_type))),
            (
                "minCompletionPercentage",
                json!(rule.min_completion_percentage),
            ),
            (
                "maxCompletionPercentage",
                json!(rule.max_completion_percentage),
            ),
            (
                "resetStrikesOnProgress",
                json!(rule.reset_strikes_on_progress),
            ),
            ("minSpeed", json!(rule.min_speed)),
            ("maxTimeHours", json!(rule.max_time_hours)),
            ("ignoreAboveSize", json!(rule.ignore_above_size)),
        ]);
        push_queue(RuleKind::Slow, &state.slow, &rule.name, owned, writes);
    }
}

fn push_queue(
    kind: RuleKind,
    list: &Value,
    name: &str,
    owned: Map<String, Value>,
    writes: &mut Vec<RuleWrite>,
) {
    if let Some(step) = plan_rule(list, owned) {
        let label = if kind == RuleKind::Stall {
            "stallRule"
        } else {
            "slowRule"
        };
        writes.push(RuleWrite {
            name: format!("{label}/{name}"),
            op: match step {
                Step::Write(id, body) => RuleOp::Queue { kind, id, body },
                Step::Broken(reason) => RuleOp::Unwritable { reason },
            },
        });
    }
}

fn download_writes(
    cfg: &CleanuparrConfig,
    ids: &BTreeMap<String, String>,
    state: &RuleState,
    download: &Value,
    writes: &mut Vec<RuleWrite>,
) {
    let cleaner = &cfg.download_cleaner;
    let empty = Value::Array(Vec::new());
    for rule in &cleaner.seeding_rules {
        let Some(client_id) = ids.get(&rule.transmission_ref) else {
            continue;
        };
        let owned = object(vec![
            ("name", json!(rule.name)),
            ("categories", json!(rule.categories)),
            ("privacyType", json!(privacy_name(rule.privacy_type))),
            ("maxRatio", json!(rule.max_ratio)),
            ("minSeedTime", json!(rule.min_seed_time_hours)),
            ("maxSeedTime", json!(rule.max_seed_time_hours)),
            ("deleteSourceFiles", json!(rule.delete_source_files)),
        ]);
        let list = state.seeding.get(client_id).unwrap_or(&empty);
        if let Some(step) = plan_rule(list, owned) {
            writes.push(RuleWrite {
                name: format!("seedingRule/{}/{}", rule.transmission_ref, rule.name),
                op: match step {
                    Step::Write(id, body) => RuleOp::Seeding {
                        client_id: client_id.clone(),
                        id,
                        body,
                    },
                    Step::Broken(reason) => RuleOp::Unwritable { reason },
                },
            });
        }
    }
    for dead in &cleaner.dead_torrents {
        let Some(client_id) = ids.get(&dead.transmission_ref) else {
            continue;
        };
        let want = json!({
            "enabled": true,
            "targetCategory": dead.target_category,
            "useTag": dead.use_tag,
            "maxStrikes": dead.max_strikes,
            "categories": dead.categories,
        });
        if holds(download, client_id, "deadTorrentConfig", &want) {
            continue;
        }
        writes.push(RuleWrite {
            name: format!("deadTorrent/{}", dead.transmission_ref),
            op: RuleOp::DeadTorrent {
                client_id: client_id.clone(),
                body: want,
            },
        });
    }
    for unlinked in &cleaner.unlinked {
        let Some(client_id) = ids.get(&unlinked.transmission_ref) else {
            continue;
        };
        let want = json!({
            "enabled": true,
            "targetCategory": unlinked.target_category,
            "useTag": unlinked.use_tag,
            "ignoredRootDirs": unlinked.ignored_root_dirs,
            "categories": unlinked.categories,
        });
        if holds(download, client_id, "unlinkedConfig", &want) {
            continue;
        }
        writes.push(RuleWrite {
            name: format!("unlinked/{}", unlinked.transmission_ref),
            op: RuleOp::Unlinked {
                client_id: client_id.clone(),
                body: want,
            },
        });
    }
}

/// `true` when the client entry of the download cleaner document holds every field of `want`.
fn holds(download: &Value, client_id: &str, field: &str, want: &Value) -> bool {
    let current = download
        .get("clients")
        .and_then(Value::as_array)
        .and_then(|clients| {
            clients
                .iter()
                .find(|c| c.get("downloadClientId").and_then(Value::as_str) == Some(client_id))
        })
        .and_then(|client| client.get(field));
    let Some(current) = current.filter(|c| c.is_object()) else {
        return false;
    };
    want.as_object().is_some_and(|fields| {
        fields
            .iter()
            .all(|(key, value)| same(current.get(key), value))
    })
}

fn arr_writes(cfg: &CleanuparrConfig, state: &RuleState, writes: &mut Vec<RuleWrite>) {
    let strikes = &cfg.arr_failed_import_max_strikes;
    for (kind, want) in [
        ("sonarr", strikes.sonarr),
        ("radarr", strikes.radarr),
        ("lidarr", strikes.lidarr),
    ] {
        let Some(want) = want else { continue };
        let current = state
            .arr
            .get(kind)
            .and_then(|doc| doc.get("failedImportMaxStrikes"))
            .and_then(Value::as_i64);
        if current != Some(i64::from(want)) {
            writes.push(RuleWrite {
                name: format!("arr/{kind}"),
                op: RuleOp::Arr {
                    kind: kind.to_owned(),
                    body: json!({ "failedImportMaxStrikes": want }),
                },
            });
        }
    }
}

/// The rule writes that bring Cleanuparr to the spec. A feature that the spec turns off gets none.
///
/// `ids` maps each resolved `transmissionRef` to its download client id.
pub(super) fn plan(
    cfg: &CleanuparrConfig,
    ids: &BTreeMap<String, String>,
    state: &RuleState,
    download: &Value,
) -> Vec<RuleWrite> {
    let mut writes = Vec::new();
    if cfg.queue_cleaner_enabled {
        queue_writes(&cfg.queue_cleaner, state, &mut writes);
        arr_writes(cfg, state, &mut writes);
    }
    if cfg.download_cleaner_enabled {
        download_writes(cfg, ids, state, download, &mut writes);
    }
    writes
}

#[cfg(test)]
#[path = "rules_tests.rs"]
mod tests;
