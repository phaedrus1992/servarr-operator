//! A fake Cleanuparr for the tests of the settings step. It keeps state, so a readback sees
//! what a write stored.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

pub(super) const CLIENT_ID: &str = "0b5c1b0e-2f0a-4c1c-9a36-3f3b0a3f6a11";
pub(super) const SECTIONS: [&str; 3] = ["queue_cleaner", "download_cleaner", "malware_blocker"];
const ARR_KINDS: [&str; 3] = ["sonarr", "radarr", "lidarr"];

pub(super) type Shared = Arc<Mutex<Value>>;

pub(super) struct Get(Shared);
impl Respond for Get {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(self.0.lock().expect("lock").clone())
    }
}

fn last_segment(request: &Request) -> String {
    request
        .url
        .path()
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn body_of(request: &Request) -> Value {
    serde_json::from_slice(&request.body).expect("json body")
}

/// A PUT that stores the body, or answers with `status` and stores nothing.
struct Put {
    state: Shared,
    status: u16,
    store: bool,
}
impl Respond for Put {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        if self.store && self.status == 200 {
            let mut state = self.state.lock().expect("lock");
            let mut body = body_of(request);
            // The per-client settings have their own routes; a section PUT leaves them alone.
            if let (Some(kept), Some(map)) = (state.get("clients").cloned(), body.as_object_mut()) {
                map.insert("clients".to_owned(), kept);
            }
            *state = body;
        }
        ResponseTemplate::new(self.status).set_body_json(json!({"message": "x"}))
    }
}

/// A PUT to `/api/<route>/<client id>` that sets a field of that client in the download document.
struct ClientFieldPut {
    download: Shared,
    field: &'static str,
    store: bool,
}
impl Respond for ClientFieldPut {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let id = last_segment(request);
        let body = body_of(request);
        if self.store {
            let mut state = self.download.lock().expect("lock");
            if let Some(clients) = state["clients"].as_array_mut() {
                for c in clients.iter_mut().filter(|c| c["downloadClientId"] == id) {
                    c[self.field] = body.clone();
                }
            }
        }
        ResponseTemplate::new(200).set_body_json(body)
    }
}

/// A POST that adds the body to a list. The id is the name, so a test can read it.
struct ListPost {
    list: Shared,
    status: u16,
    store: bool,
}
impl Respond for ListPost {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let mut item = body_of(request);
        if self.store && self.status < 300 {
            let mut list = self.list.lock().expect("lock");
            let items = list.as_array_mut().expect("array");
            // Cleanuparr ids are GUIDs, and the client refuses any other id.
            item["id"] = json!(format!("00000000-0000-0000-0000-{:012}", items.len()));
            items.push(item);
        }
        ResponseTemplate::new(self.status).set_body_json(json!({}))
    }
}

/// A PUT that replaces the item with the id of the last path segment.
struct ListPut {
    list: Shared,
    status: u16,
    store: bool,
}
impl Respond for ListPut {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let id = last_segment(request);
        let mut item = body_of(request);
        if self.store && self.status < 300 {
            item["id"] = json!(id);
            let mut list = self.list.lock().expect("lock");
            let items = list.as_array_mut().expect("array");
            if let Some(slot) = items.iter_mut().find(|i| i["id"] == id) {
                *slot = item;
            }
        }
        ResponseTemplate::new(self.status).set_body_json(json!({}))
    }
}

/// `GET /api/configuration/<kind>`: the instances and the failed-import strikes.
/// A fault status answers with that status instead, and stores nothing.
struct ArrGet {
    kind: &'static str,
    instances: Value,
    strikes: Shared,
    fault: Option<u16>,
}
impl Respond for ArrGet {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        if let Some(status) = self.fault {
            return ResponseTemplate::new(status).set_body_json(json!({"message": "x"}));
        }
        let strikes = self.strikes.lock().expect("lock")[self.kind].clone();
        let strikes = if strikes.is_null() {
            json!(-1)
        } else {
            strikes
        };
        ResponseTemplate::new(200)
            .set_body_json(json!({"instances": self.instances, "failedImportMaxStrikes": strikes}))
    }
}

struct ArrPut {
    kind: &'static str,
    strikes: Shared,
    store: bool,
}
impl Respond for ArrPut {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        if self.store {
            self.strikes.lock().expect("lock")[self.kind] =
                body_of(request)["failedImportMaxStrikes"].clone();
        }
        ResponseTemplate::new(200).set_body_json(json!({}))
    }
}

const RULE_MAP: &str = "cleanuparr-rule-ids";

/// The ConfigMap list of the cluster: the stored rule record, or no item.
struct MapList(Shared);
impl Respond for MapList {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        let map = self.0.lock().expect("lock").clone();
        let items = if map.is_null() { vec![] } else { vec![map] };
        ResponseTemplate::new(200).set_body_json(json!({
            "apiVersion": "v1", "kind": "List", "metadata": {}, "items": items
        }))
    }
}

/// The server-side apply of the rule record.
struct MapApply(Shared);
impl Respond for MapApply {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let map = body_of(request);
        *self.0.lock().expect("lock") = map.clone();
        ResponseTemplate::new(200).set_body_json(map)
    }
}

/// Keeps the rule record of a status apply.
struct StatusApply(Shared);
impl Respond for StatusApply {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        *self.0.lock().expect("lock") = body_of(request)["status"]["cleanuparrRuleRecord"].clone();
        ResponseTemplate::new(200).set_body_json(json!({
            "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
            "metadata": {"name": "cleanuparr", "namespace": "media"},
            "spec": {"app": "Cleanuparr"}
        }))
    }
}

/// The state of the fake Cleanuparr, and the faults it injects.
pub(super) struct Fake {
    pub(super) queue: Shared,
    pub(super) download: Shared,
    pub(super) malware: Shared,
    pub(super) stall: Shared,
    pub(super) slow: Shared,
    pub(super) seeding: Shared,
    pub(super) strikes: Shared,
    /// The ConfigMap that records the rules of the operator. `null` means none.
    pub(super) rule_map: Shared,
    /// The record that the operator copied into the app status. `null` means none.
    pub(super) status_copy: Shared,
    pub(super) clients: Value,
    pub(super) arr: bool,
    pub(super) put_status: Option<(&'static str, u16)>,
    /// The status of every rule write. 200 means success.
    pub(super) rule_status: u16,
    pub(super) ignore_puts: bool,
    /// The (kind, status) pair that makes one Arr config read fail.
    arr_status: Option<(&'static str, u16)>,
}

impl Fake {
    pub(super) fn new() -> Self {
        let on = |v: Value| Arc::new(Mutex::new(v));
        Self {
            queue: on(
                json!({"enabled": false, "cronExpression": "0 0/5 * * * ?", "extra": {"keep": [1]}}),
            ),
            download: on(
                json!({"enabled": false, "ignoredDownloads": ["x"], "clients": [
                    {"downloadClientId": CLIENT_ID, "downloadClientName": "transmission", "orphanedFilesConfig": null,
                     "deadTorrentConfig": null, "unlinkedConfig": null}
                ]}),
            ),
            malware: on(json!({"enabled": false, "deletePrivate": true,
                "sonarr": {"enabled": false, "blocklistType": "Whitelist", "blocklistPath": null},
                "radarr": {"enabled": false, "blocklistType": "Whitelist", "blocklistPath": null},
                "lidarr": {"enabled": false, "blocklistType": "Whitelist", "blocklistPath": "keep"}})),
            stall: on(json!([])),
            slow: on(json!([])),
            seeding: on(json!([])),
            strikes: on(json!({})),
            status_copy: on(Value::Null),
            rule_map: on(Value::Null),
            clients: json!({"clients": [{"id": CLIENT_ID, "name": "transmission", "typeName": "Transmission", "enabled": true}]}),
            arr: true,
            put_status: None,
            rule_status: 200,
            ignore_puts: false,
            arr_status: None,
        }
    }

    pub(super) fn state(&self, route: &str) -> Shared {
        match route {
            "queue_cleaner" => self.queue.clone(),
            "download_cleaner" => self.download.clone(),
            _ => self.malware.clone(),
        }
    }

    pub(super) async fn mount(&self, server: &MockServer) {
        self.mount_sections(server).await;
        self.mount_clients(server).await;
        self.mount_rules(server).await;
        self.mount_rule_map(server).await;
    }

    async fn mount_rule_map(&self, server: &MockServer) {
        let base = "/api/v1/namespaces/media/configmaps";
        Mock::given(method("GET"))
            .and(path(base))
            .respond_with(MapList(self.rule_map.clone()))
            .mount(server)
            .await;
        Mock::given(method("PATCH"))
            .and(path(format!("{base}/{RULE_MAP}")))
            .respond_with(MapApply(self.rule_map.clone()))
            .mount(server)
            .await;
        Mock::given(method("PATCH"))
            .and(path(
                "/apis/servarr.dev/v1alpha1/namespaces/media/servarrapps/cleanuparr/status",
            ))
            .respond_with(StatusApply(self.status_copy.clone()))
            .mount(server)
            .await;
    }

    /// Record rules as made by the operator, as an earlier run does.
    pub(super) fn own(&self, lists: Value) {
        *self.rule_map.lock().expect("lock") = json!({
            "apiVersion": "v1", "kind": "ConfigMap",
            "metadata": {"name": RULE_MAP, "namespace": "media", "ownerReferences": [{
                "apiVersion": "servarr.dev/v1alpha1", "kind": "ServarrApp",
                "name": "cleanuparr", "uid": "uid-cleanuparr"}]},
            "data": {"ownership": lists.to_string()}
        });
    }

    async fn mount_sections(&self, server: &MockServer) {
        for route in SECTIONS {
            let url = format!("/api/configuration/{route}");
            Mock::given(method("GET"))
                .and(path(url.clone()))
                .respond_with(Get(self.state(route)))
                .mount(server)
                .await;
            let status = self
                .put_status
                .filter(|(r, _)| *r == route)
                .map_or(200, |(_, s)| s);
            Mock::given(method("PUT"))
                .and(path(url))
                .respond_with(Put {
                    state: self.state(route),
                    status,
                    store: !self.ignore_puts,
                })
                .mount(server)
                .await;
        }
    }

    async fn mount_clients(&self, server: &MockServer) {
        let store = !self.ignore_puts;
        for (route, field) in [
            ("orphaned-files-config", "orphanedFilesConfig"),
            ("dead-torrent-config", "deadTorrentConfig"),
            ("unlinked-config", "unlinkedConfig"),
        ] {
            Mock::given(method("PUT"))
                .and(path_regex(format!("^/api/{route}/.+$")))
                .respond_with(ClientFieldPut {
                    download: self.download.clone(),
                    field,
                    store,
                })
                .mount(server)
                .await;
        }
        Mock::given(method("GET"))
            .and(path("/api/configuration/download_client"))
            .respond_with(ResponseTemplate::new(200).set_body_json(self.clients.clone()))
            .mount(server)
            .await;
        for kind in ARR_KINDS {
            let instances = if self.arr && kind == "sonarr" {
                json!([{"name": "Sonarr"}])
            } else {
                json!([])
            };
            let url = format!("/api/configuration/{kind}");
            let fault = self.arr_status.filter(|(k, _)| *k == kind).map(|(_, s)| s);
            Mock::given(method("GET"))
                .and(path(url.clone()))
                .respond_with(ArrGet {
                    kind,
                    instances,
                    strikes: self.strikes.clone(),
                    fault,
                })
                .mount(server)
                .await;
            Mock::given(method("PUT"))
                .and(path(url))
                .respond_with(ArrPut {
                    kind,
                    strikes: self.strikes.clone(),
                    store,
                })
                .mount(server)
                .await;
        }
    }

    async fn mount_rules(&self, server: &MockServer) {
        let (status, store) = (self.rule_status, !self.ignore_puts);
        for (route, list) in [("stall", &self.stall), ("slow", &self.slow)] {
            let base = format!("/api/queue-rules/{route}");
            Mock::given(method("GET"))
                .and(path(base.clone()))
                .respond_with(Get(list.clone()))
                .mount(server)
                .await;
            Mock::given(method("POST"))
                .and(path(base.clone()))
                .respond_with(ListPost {
                    list: list.clone(),
                    status,
                    store,
                })
                .mount(server)
                .await;
            Mock::given(method("PUT"))
                .and(path_regex(format!("^{base}/.+$")))
                .respond_with(ListPut {
                    list: list.clone(),
                    status,
                    store,
                })
                .mount(server)
                .await;
        }
        let base = format!("/api/seeding-rules/{CLIENT_ID}");
        Mock::given(method("GET"))
            .and(path(base.clone()))
            .respond_with(Get(self.seeding.clone()))
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path(base))
            .respond_with(ListPost {
                list: self.seeding.clone(),
                status,
                store,
            })
            .mount(server)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex("^/api/seeding-rules/.+$"))
            .respond_with(ListPut {
                list: self.seeding.clone(),
                status,
                store,
            })
            .mount(server)
            .await;
    }
}
