use super::*;
use servarr_crds::CleanuparrConfig;

const CLIENT: &str = "0b5c1b0e-2f0a-4c1c-9a36-3f3b0a3f6a11";

fn cfg(value: Value) -> CleanuparrConfig {
    serde_json::from_value(value).expect("config")
}

fn empty_state() -> RuleState {
    RuleState {
        stall: json!([]),
        slow: json!([]),
        seeding: BTreeMap::new(),
        arr: BTreeMap::new(),
    }
}

fn ids() -> BTreeMap<String, String> {
    BTreeMap::from([("tx".to_owned(), CLIENT.to_owned())])
}

fn names(writes: &[RuleWrite]) -> Vec<&str> {
    writes.iter().map(|w| w.name.as_str()).collect()
}

fn queue_body(write: &RuleWrite) -> (&Option<String>, &Value) {
    match &write.op {
        RuleOp::Queue { id, body, .. } => (id, body),
        _ => panic!("not a queue write"),
    }
}

#[test]
fn a_fresh_queue_document_gets_the_failed_import_settings_and_keeps_other_fields() {
    let doc = json!({"enabled": false, "errored": {"maxStrikes": 5}, "failedImport": {"forceImport": true, "maxStrikes": 0}});
    let q = cfg(json!({})).queue_cleaner;
    let out = queue_document(&doc, &q).expect("changed");
    assert_eq!(out["failedImport"]["maxStrikes"], 12);
    assert_eq!(out["failedImport"]["patternMode"], "Exclude");
    assert_eq!(out["failedImport"]["ignorePrivate"], true);
    assert_eq!(out["failedImport"]["deletePrivate"], false);
    assert_eq!(out["failedImport"]["skipIfNotFoundInClient"], true);
    assert_eq!(out["failedImport"]["patterns"], json!([]));
    assert_eq!(
        out["failedImport"]["forceImport"], true,
        "unowned nested field stays"
    );
    assert_eq!(out["errored"], json!({"maxStrikes": 5}));
    assert_eq!(out["downloadingMetadataMaxStrikes"], 12);
    assert!(queue_document(&out, &q).is_none(), "idempotent");
}

#[test]
fn a_numeric_pattern_mode_stays_numeric() {
    let q = cfg(
        json!({"queueCleaner": {"failedImport": {"patternMode": "Include", "patterns": ["x"]}}}),
    )
    .queue_cleaner;
    let out = queue_document(&json!({"failedImport": {"patternMode": 0}}), &q).expect("changed");
    assert_eq!(out["failedImport"]["patternMode"], 1);
    let named =
        queue_document(&json!({"failedImport": {"patternMode": "Exclude"}}), &q).expect("changed");
    assert_eq!(named["failedImport"]["patternMode"], "Include");
}

#[test]
fn a_failed_import_that_is_not_an_object_is_replaced() {
    let q = cfg(json!({})).queue_cleaner;
    let out = queue_document(&json!({"failedImport": null}), &q).expect("changed");
    assert_eq!(out["failedImport"]["maxStrikes"], 12);
}

#[test]
fn the_default_config_makes_the_two_default_rules_and_nothing_else() {
    let writes = plan(&cfg(json!({})), &ids(), &empty_state(), &json!({}));
    assert_eq!(
        names(&writes),
        ["stallRule/operator-stall", "slowRule/operator-slow"]
    );
    let (id, body) = queue_body(&writes[0]);
    assert!(id.is_none());
    assert_eq!(body["maxStrikes"], 24);
    assert_eq!(body["privacyType"], "Public");
    assert_eq!(body["enabled"], true);
    let (_, slow) = queue_body(&writes[1]);
    assert_eq!(slow["maxTimeHours"], 72.0);
    assert_eq!(slow["minSpeed"], "");
}

fn stall(extra: Value) -> Value {
    let mut rule = json!({
        "id": "r1", "name": "operator-stall", "enabled": true, "maxStrikes": 24, "privacyType": "Public",
        "contentType": "All", "minCompletionPercentage": 0, "maxCompletionPercentage": 100,
        "deletePrivateTorrentsFromClient": false, "changeCategory": false,
        "resetStrikesOnProgress": true, "minimumProgress": null
    });
    rule.as_object_mut()
        .expect("object")
        .extend(extra.as_object().expect("object").clone());
    rule
}

fn slow() -> Value {
    json!({"id": "r2", "name": "operator-slow", "enabled": true, "maxStrikes": 24, "privacyType": "Public",
        "minCompletionPercentage": 0, "maxCompletionPercentage": 100, "resetStrikesOnProgress": true,
        "minSpeed": "", "maxTimeHours": 72, "ignoreAboveSize": ""})
}

#[test]
fn rules_that_hold_the_spec_need_no_write_even_with_other_number_and_empty_forms() {
    let state = RuleState {
        stall: json!([stall(json!({}))]),
        slow: json!([slow()]),
        ..empty_state()
    };
    assert!(plan(&cfg(json!({})), &ids(), &state, &json!({})).is_empty());
}

#[test]
fn a_rule_that_differs_is_updated_by_id_and_keeps_fields_the_spec_does_not_own() {
    let state = RuleState {
        stall: json!([stall(
            json!({"maxStrikes": 5, "contentType": "Upgrade", "deletePrivateTorrentsFromClient": true})
        )]),
        slow: json!([slow()]),
        ..empty_state()
    };
    let writes = plan(&cfg(json!({})), &ids(), &state, &json!({}));
    assert_eq!(writes.len(), 1);
    let (id, body) = queue_body(&writes[0]);
    assert_eq!(id.as_deref(), Some("r1"));
    assert_eq!(body["maxStrikes"], 24);
    assert_eq!(body["contentType"], "Upgrade");
    assert_eq!(body["deletePrivateTorrentsFromClient"], true);
    assert!(body.get("id").is_none(), "the id is in the URL");
    assert!(
        body.get("minimumProgress").is_none(),
        "a null field is left out"
    );
}

#[test]
fn a_rule_is_found_by_name_without_regard_to_case() {
    let state = RuleState {
        stall: json!([stall(json!({"name": "OPERATOR-Stall", "maxStrikes": 5}))]),
        slow: json!([slow()]),
        ..empty_state()
    };
    let writes = plan(&cfg(json!({})), &ids(), &state, &json!({}));
    assert_eq!(queue_body(&writes[0]).0.as_deref(), Some("r1"));
}

#[test]
fn an_empty_list_removes_no_rule_and_makes_none() {
    let cfg = cfg(json!({"queueCleaner": {"stallRules": [], "slowRules": []}}));
    let state = RuleState {
        stall: json!([stall(json!({}))]),
        ..empty_state()
    };
    assert!(plan(&cfg, &ids(), &state, &json!({})).is_empty());
}

#[test]
fn a_disabled_feature_gets_no_rule_write() {
    let all = json!({
        "downloadCleaner": {"seedingRules": [{"transmissionRef": "tx", "name": "tv", "categories": ["a"]}]},
        "arrFailedImportMaxStrikes": {"sonarr": 12}
    });
    let on = plan(&cfg(all.clone()), &ids(), &empty_state(), &json!({}));
    assert_eq!(on.len(), 4);
    let mut queue_off = cfg(all.clone());
    queue_off.queue_cleaner_enabled = false;
    assert_eq!(
        names(&plan(&queue_off, &ids(), &empty_state(), &json!({}))),
        ["seedingRule/tx/tv"]
    );
    let mut download_off = cfg(all);
    download_off.download_cleaner_enabled = false;
    assert_eq!(
        plan(&download_off, &ids(), &empty_state(), &json!({})).len(),
        3
    );
}

#[test]
fn a_seeding_rule_is_made_for_the_resolved_client_and_updated_by_id() {
    let spec = json!({"downloadCleaner": {"seedingRules": [{"transmissionRef": "tx", "name": "tv", "categories": ["tv-sonarr"]}]},
        "queueCleaner": {"stallRules": [], "slowRules": []}});
    let made = plan(&cfg(spec.clone()), &ids(), &empty_state(), &json!({}));
    let RuleOp::Seeding {
        client_id,
        id,
        body,
    } = &made[0].op
    else {
        panic!("seeding")
    };
    assert_eq!(client_id, CLIENT);
    assert!(id.is_none());
    assert_eq!(body["maxRatio"], 2.0);
    assert_eq!(body["maxSeedTime"], 168.0);
    assert_eq!(body["deleteSourceFiles"], true);

    let existing = json!([{"id": "s1", "name": "TV", "categories": ["tv-sonarr"], "privacyType": "Public",
        "maxRatio": 2, "minSeedTime": 0, "maxSeedTime": 168, "deleteSourceFiles": true,
        "priority": 3, "minSeeders": null, "tagsAny": ["keep"]}]);
    let same_state = RuleState {
        seeding: BTreeMap::from([(CLIENT.to_owned(), existing.clone())]),
        ..empty_state()
    };
    let again = plan(&cfg(spec.clone()), &ids(), &same_state, &json!({}));
    assert!(again.is_empty(), "{:?}", names(&again));

    let mut changed = existing;
    changed[0]["maxRatio"] = json!(1);
    let state = RuleState {
        seeding: BTreeMap::from([(CLIENT.to_owned(), changed)]),
        ..empty_state()
    };
    let updated = plan(&cfg(spec), &ids(), &state, &json!({}));
    let RuleOp::Seeding { id, body, .. } = &updated[0].op else {
        panic!("seeding")
    };
    assert_eq!(id.as_deref(), Some("s1"));
    assert_eq!(body["maxRatio"], 2.0);
    assert_eq!(body["priority"], 3);
    assert_eq!(body["tagsAny"], json!(["keep"]));
    assert!(body.get("minSeeders").is_none());
}

#[test]
fn an_unresolved_reference_is_skipped_by_the_plan() {
    let spec = json!({"downloadCleaner": {"deadTorrents": [{"transmissionRef": "gone", "categories": ["a"]}]},
        "queueCleaner": {"stallRules": [], "slowRules": []}});
    assert!(plan(&cfg(spec), &ids(), &empty_state(), &json!({})).is_empty());
}

#[test]
fn dead_torrent_and_unlinked_settings_are_written_until_the_client_holds_them() {
    let spec = json!({"downloadCleaner": {
            "deadTorrents": [{"transmissionRef": "tx", "categories": ["tv"]}],
            "unlinked": [{"transmissionRef": "tx", "categories": ["tv"], "ignoredRootDirs": ["/downloads/keep"]}]},
        "queueCleaner": {"stallRules": [], "slowRules": []}});
    let writes = plan(&cfg(spec.clone()), &ids(), &empty_state(), &json!({}));
    assert_eq!(names(&writes), ["deadTorrent/tx", "unlinked/tx"]);
    let RuleOp::DeadTorrent { body, .. } = &writes[0].op else {
        panic!("dead")
    };
    assert_eq!(body["maxStrikes"], 24);
    assert_eq!(body["targetCategory"], "cleanuparr-dead");

    let download = json!({"clients": [{"downloadClientId": CLIENT,
        "deadTorrentConfig": {"enabled": true, "targetCategory": "cleanuparr-dead", "useTag": false, "maxStrikes": 24, "categories": ["tv"]},
        "unlinkedConfig": {"enabled": true, "targetCategory": "cleanuparr-unlinked", "useTag": false, "ignoredRootDirs": ["/downloads/keep"], "categories": ["tv"]}}]});
    assert!(plan(&cfg(spec.clone()), &ids(), &empty_state(), &download).is_empty());
    let mut drift = download;
    drift["clients"][0]["deadTorrentConfig"]["enabled"] = json!(false);
    assert_eq!(
        names(&plan(&cfg(spec), &ids(), &empty_state(), &drift)),
        ["deadTorrent/tx"]
    );
}

#[test]
fn per_arr_strikes_are_written_only_when_set_and_different() {
    let spec = |sonarr: i16| {
        cfg(
            json!({"arrFailedImportMaxStrikes": {"sonarr": sonarr}, "queueCleaner": {"stallRules": [], "slowRules": []}}),
        )
    };
    let state = |current: i64| RuleState {
        arr: BTreeMap::from([(
            "sonarr".to_owned(),
            json!({"failedImportMaxStrikes": current, "instances": []}),
        )]),
        ..empty_state()
    };
    assert_eq!(
        names(&plan(&spec(12), &ids(), &state(-1), &json!({}))),
        ["arr/sonarr"]
    );
    assert!(plan(&spec(12), &ids(), &state(12), &json!({})).is_empty());
    assert!(
        plan(
            &cfg(json!({"queueCleaner": {"stallRules": [], "slowRules": []}})),
            &ids(),
            &state(-1),
            &json!({})
        )
        .is_empty()
    );
    let missing = plan(&spec(12), &ids(), &empty_state(), &json!({}));
    assert_eq!(names(&missing), ["arr/sonarr"], "an unread kind is written");
}

/// Apply a write to the state the way Cleanuparr would, so a second plan can run.
fn apply(state: &mut RuleState, write: &RuleWrite) {
    let upsert = |list: &mut Value, id: &Option<String>, body: &Value| {
        let mut item = body.clone();
        item["id"] = json!(
            id.clone()
                .unwrap_or_else(|| item["name"].as_str().unwrap_or("new").to_owned())
        );
        let items = list.as_array_mut().expect("array");
        match items.iter().position(|r| r["id"] == item["id"]) {
            Some(index) => items[index] = item,
            None => items.push(item),
        }
    };
    match &write.op {
        RuleOp::Queue {
            kind: RuleKind::Stall,
            id,
            body,
        } => upsert(&mut state.stall, id, body),
        RuleOp::Queue {
            kind: RuleKind::Slow,
            id,
            body,
        } => upsert(&mut state.slow, id, body),
        RuleOp::Seeding {
            client_id,
            id,
            body,
        } => {
            upsert(
                state
                    .seeding
                    .entry(client_id.clone())
                    .or_insert_with(|| json!([])),
                id,
                body,
            );
        }
        RuleOp::Arr { kind, body } => {
            state.arr.insert(kind.clone(), body.clone());
        }
        RuleOp::DeadTorrent { .. } | RuleOp::Unlinked { .. } | RuleOp::Unwritable { .. } => {}
    }
}

#[test]
fn a_second_plan_after_the_writes_is_empty() {
    let spec = cfg(json!({
        "queueCleaner": {"stallRules": [{"name": "a", "minimumProgress": "10 MB"}, {"name": "b", "minCompletionPercentage": 50}],
            "slowRules": [{"name": "s", "minSpeed": "100 KB", "ignoreAboveSize": "50 GB"}]},
        "downloadCleaner": {"seedingRules": [{"transmissionRef": "tx", "name": "tv", "categories": ["x"], "maxRatio": 1.5}]},
        "arrFailedImportMaxStrikes": {"sonarr": 12, "radarr": 0, "lidarr": -1}
    }));
    let mut state = empty_state();
    let first = plan(&spec, &ids(), &state, &json!({}));
    assert!(!first.is_empty());
    for write in &first {
        apply(&mut state, write);
    }
    // Dead and unlinked are held in the download document, not in the lists.
    let second = plan(&spec, &ids(), &state, &json!({}));
    assert!(second.is_empty(), "{:?}", names(&second));
}

fn only_stall(list: Value) -> RuleState {
    RuleState {
        stall: list,
        ..empty_state()
    }
}

#[test]
fn a_rule_that_differs_but_has_no_usable_id_is_an_unwritable_write() {
    for existing in [
        json!({"name": "operator-stall", "maxStrikes": 5}),
        json!({"id": 7, "name": "operator-stall", "maxStrikes": 5}),
    ] {
        let state = only_stall(json!([existing]));
        let writes = plan(&cfg(json!({})), &ids(), &state, &json!({}));
        let stall = writes
            .iter()
            .find(|w| w.name == "stallRule/operator-stall")
            .expect("stall write");
        assert!(
            matches!(&stall.op, RuleOp::Unwritable { reason } if reason.contains("operator-stall")),
            "a rule without a string id must fail loudly"
        );
    }
}

#[test]
fn a_numeric_privacy_type_is_kept_numeric_and_does_not_loop() {
    let spec = json!({"queueCleaner": {"stallRules": [
        {"name": "s", "privacyType": "Private"}]}});
    let state = only_stall(json!([{
        "id": "00000000-0000-0000-0000-000000000001", "name": "s", "enabled": true,
        "maxStrikes": 24, "privacyType": 1, "minCompletionPercentage": 0,
        "maxCompletionPercentage": 100, "resetStrikesOnProgress": true
    }]));
    let writes = plan(&cfg(spec), &ids(), &state, &json!({}));
    assert!(
        names(&writes).iter().all(|n| *n != "stallRule/s"),
        "a stored 1 is Private"
    );
}

#[test]
fn a_new_rule_is_sent_without_null_fields() {
    let writes = plan(&cfg(json!({})), &ids(), &empty_state(), &json!({}));
    for write in &writes {
        if let RuleOp::Queue { body, .. } = &write.op {
            assert!(
                body.as_object()
                    .expect("object")
                    .values()
                    .all(|v| !v.is_null()),
                "{} holds a null",
                write.name
            );
        }
    }
}

#[test]
fn an_empty_list_equals_a_missing_or_null_field() {
    assert!(same(None, &json!([])));
    assert!(same(Some(&Value::Null), &json!([])));
    assert!(same(Some(&json!([])), &json!([])));
    assert!(!same(Some(&json!(["a"])), &json!([])));
    assert!(!same(None, &json!(["a"])));
}
