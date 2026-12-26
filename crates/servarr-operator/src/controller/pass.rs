//! The values that every step of one reconcile pass shares.

use super::*;
use k8s_openapi::api::core::v1::ObjectReference;
use serde::Serialize;
use serde::de::DeserializeOwned;

pub(super) struct Pass<'a> {
    pub(super) app: &'a ServarrApp,
    pub(super) ctx: &'a Context,
    pub(super) client: &'a Client,
    pub(super) name: String,
    pub(super) ns: String,
    pub(super) pp: PatchParams,
    pub(super) recorder: Recorder,
    pub(super) obj_ref: ObjectReference,
}

impl<'a> Pass<'a> {
    pub(super) fn new(app: &'a ServarrApp, ctx: &'a Context) -> Self {
        Self {
            app,
            ctx,
            client: &ctx.client,
            name: app.name_any(),
            ns: app.namespace().unwrap_or_else(|| "default".into()),
            pp: PatchParams::apply(FIELD_MANAGER).force(),
            recorder: Recorder::new(ctx.client.clone(), ctx.reporter.clone()),
            obj_ref: app.object_ref(&()),
        }
    }

    pub(super) fn base_url_override(&self) -> Option<&str> {
        self.ctx.app_api_base_override.as_deref()
    }

    pub(super) async fn publish(&self, event: TenantEvent) {
        publish_event(&self.recorder, &self.obj_ref, event).await;
    }

    /// Server-side apply `object` under its own name, or under the app name when it has none.
    pub(super) async fn apply<K>(&self, object: Option<K>, what: &str) -> Result<(), Error>
    where
        K: Resource<DynamicType = (), Scope = k8s_openapi::NamespaceResourceScope>
            + Clone
            + std::fmt::Debug
            + Serialize
            + DeserializeOwned,
    {
        let Some(object) = object else {
            return Ok(());
        };
        let object_name = object.meta().name.as_deref().unwrap_or(&self.name);
        tracing::debug!(name = %self.name, object_name, "SSA: applying {what}");
        Api::<K>::namespaced(self.client.clone(), &self.ns)
            .patch(object_name, &self.pp, &Patch::Apply(&object))
            .await
            .map_err(apply_error(format!("{what} {object_name}")))?;
        Ok(())
    }

    /// Server-side apply an object of an API group that `k8s-openapi` does not hold.
    pub(super) async fn apply_dynamic<T: Serialize>(
        &self,
        api_resource: &kube::discovery::ApiResource,
        object: &T,
    ) -> Result<(), Error> {
        let api = Api::<kube::api::DynamicObject>::namespaced_with(
            self.client.clone(),
            &self.ns,
            api_resource,
        );
        let data = serde_json::to_value(object).map_err(Error::Serialization)?;
        tracing::debug!(name = %self.name, "SSA: applying {}", api_resource.kind);
        api.patch(&self.name, &self.pp, &Patch::Apply(data))
            .await
            .map_err(apply_error(format!("{} {}", api_resource.kind, self.name)))?;
        Ok(())
    }
}

/// The error of a failed write, which names the object in the Event.
pub(super) fn apply_error(what: String) -> impl FnOnce(kube::Error) -> Error {
    move |source| Error::Apply {
        what,
        source: Box::new(source),
    }
}
