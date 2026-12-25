//! Apply the child apps tier by tier.

use super::*;

/// What one pass over the tiers saw.
#[derive(Debug, Default)]
pub(super) struct Rollout {
    pub(super) app_statuses: Vec<StackAppStatus>,
    pub(super) ready_count: i32,
    pub(super) current_tier: Option<u8>,
    /// Each app of the last applied tier is ready or bypassed.
    pub(super) all_previous_ready: bool,
    /// The child apps that the API server refused, with the cause.
    pub(super) rejected: Vec<String>,
}

/// The child apps of each tier.
pub(super) type Tiers = BTreeMap<u8, Vec<(String, ServarrAppSpec, AppType)>>;

/// The parts of one reconcile that each child apply needs.
struct Apply<'a> {
    stack: &'a MediaStack,
    api: &'a Api<ServarrApp>,
    params: &'a PatchParams,
}

/// Apply each tier whose earlier tiers are ready, or were blocked for too long.
pub(super) async fn roll_out(
    stack: &MediaStack,
    api: &Api<ServarrApp>,
    params: &PatchParams,
    tiers: &Tiers,
) -> Result<Rollout, Error> {
    let apply = Apply { stack, api, params };
    let name = stack.name_any();
    let status = stack.status.as_ref();
    let blocked_since = status.and_then(|s| s.tier_blocked_since.as_deref());
    let bypassed: HashSet<&str> = status
        .into_iter()
        .flat_map(|s| &s.app_statuses)
        .filter(|a| a.bypassed)
        .map(|a| a.name.as_str())
        .collect();

    let mut done = Rollout {
        all_previous_ready: true,
        ..Rollout::default()
    };
    for (&tier, apps) in tiers {
        if tier > 0 && !done.all_previous_ready {
            if !timed_out(blocked_since) {
                done.app_statuses.extend(waiting(tier, apps));
                continue;
            }
            warn!(
                %name, tier,
                timeout_secs = TIER_TIMEOUT_SECS,
                "tier rollout timed out; advancing past unready apps"
            );
            // Later passes must not block on these apps again.
            for app in done.app_statuses.iter_mut().filter(|a| !a.ready) {
                app.bypassed = true;
            }
            done.all_previous_ready = true;
        }

        done.current_tier = Some(tier);

        for (child_name, spec, app_type) in apps {
            if let Some(cause) = apply.child(child_name, spec, tier).await? {
                done.rejected.push(format!("{child_name}: {cause}"));
            }
            // A bypassed app counts as ready for the next tier, and keeps its real state.
            let was_bypassed = bypassed.contains(child_name.as_str());
            let ready = read_child_ready(apply.api, &name, child_name).await;
            done.ready_count += i32::from(ready);
            done.all_previous_ready &= ready || was_bypassed;
            done.app_statuses.push(StackAppStatus {
                name: child_name.clone(),
                app_type: app_type.as_str().to_string(),
                tier,
                ready,
                enabled: true,
                bypassed: was_bypassed && !ready,
            });
        }
    }
    Ok(done)
}

/// Whether a tier that was blocked since `since` waited long enough.
fn timed_out(since: Option<&str>) -> bool {
    since
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .is_some_and(|since| {
            let waited = chrono::Utc::now() - since.with_timezone(&chrono::Utc);
            waited.num_seconds() >= TIER_TIMEOUT_SECS
        })
}

/// The statuses of a tier that is not applied yet.
fn waiting(
    tier: u8,
    apps: &[(String, ServarrAppSpec, AppType)],
) -> impl Iterator<Item = StackAppStatus> {
    apps.iter().map(move |(name, _, app_type)| StackAppStatus {
        name: name.clone(),
        app_type: app_type.as_str().to_string(),
        tier,
        ready: false,
        enabled: true,
        bypassed: false,
    })
}

impl Apply<'_> {
    /// Apply one child app. Returns the cause when the API server refuses it, so that one
    /// refused child does not stop the other apps (#931).
    async fn child(
        &self,
        child_name: &str,
        spec: &ServarrAppSpec,
        tier: u8,
    ) -> Result<Option<String>, Error> {
        let value = self.child_value(child_name, spec, tier)?;
        let Err(e) = self
            .api
            .patch(child_name, self.params, &Patch::Apply(value))
            .await
        else {
            return Ok(None);
        };
        let Some(cause) = stack_rejects::rejection(&e) else {
            return Err(Error::Kube(e));
        };
        warn!(name = %self.stack.name_any(), child = %child_name, error = %kube_err_summary(&e),
            "the API server refused a child app");
        Ok(Some(cause))
    }

    /// The child `ServarrApp`, owned by the stack and labeled with its tier.
    fn child_value(
        &self,
        child_name: &str,
        spec: &ServarrAppSpec,
        tier: u8,
    ) -> Result<serde_json::Value, Error> {
        // A stack without a UID cannot own children.
        let owner = self.stack.controller_owner_ref(&()).ok_or(Error::Internal(
            "MediaStack has no UID, so it cannot own child apps",
        ))?;
        let mut child = ServarrApp::new(child_name, spec.clone());
        child.metadata.namespace = Some(self.stack.namespace().unwrap_or_else(|| "default".into()));
        child.metadata.owner_references = Some(vec![owner]);
        child.metadata.labels = Some(
            [
                ("servarr.dev/stack", self.stack.name_any()),
                ("servarr.dev/tier", tier.to_string()),
                ("app.kubernetes.io/managed-by", FIELD_MANAGER.to_string()),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
        );
        serde_json::to_value(&child).map_err(Error::Serialization)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_old_timestamp_times_out() {
        assert!(!timed_out(None));
        assert!(!timed_out(Some("not a time")));
        assert!(!timed_out(Some(&chrono_now())));
        assert!(timed_out(Some("2020-01-01T00:00:00Z")));
    }
}
