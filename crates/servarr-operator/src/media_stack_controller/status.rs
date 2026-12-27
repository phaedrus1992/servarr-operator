//! The status of a `MediaStack`.

use super::*;
use crate::apply_error::stack_apply_error;

/// The phase of a stack with `total` child apps, of which `ready` are ready.
fn phase_of(total: i32, ready: i32, was_ready: bool) -> StackPhase {
    if total == 0 {
        StackPhase::Pending
    } else if ready == total {
        StackPhase::Ready
    } else if was_ready && ready < total {
        StackPhase::Degraded
    } else if ready > 0 {
        StackPhase::RollingOut
    } else {
        StackPhase::Pending
    }
}

/// When the current tier first blocked. A new tier gets a new timer.
fn blocked_since(
    rollout: &rollout::Rollout,
    total: i32,
    previous: Option<&MediaStackStatus>,
    now: &str,
) -> Option<String> {
    if rollout.ready_count == total {
        None
    } else if rollout.current_tier != previous.and_then(|s| s.current_tier) {
        Some(now.to_string())
    } else if !rollout.all_previous_ready {
        previous
            .and_then(|s| s.tier_blocked_since.clone())
            .or_else(|| Some(now.to_string()))
    } else {
        None
    }
}

/// The status after the child apps of a valid stack were applied.
pub(super) fn rolled_out(
    stack: &MediaStack,
    mut rollout: rollout::Rollout,
    total: i32,
    stuck: &StuckOrphans,
) -> MediaStackStatus {
    let name = stack.name_any();
    let previous = stack.status.as_ref();
    let now = chrono_now();
    let was_ready = previous.is_some_and(|s| s.phase == StackPhase::Ready);
    let phase = phase_of(total, rollout.ready_count, was_ready);
    let tier_blocked_since = blocked_since(&rollout, total, previous, &now);

    let disabled = stack.spec.apps.iter().filter(|app| !app.enabled);
    rollout
        .app_statuses
        .extend(disabled.map(|app| StackAppStatus {
            name: app.child_name(&name),
            app_type: app.app.as_str().to_string(),
            tier: app.app.tier(),
            ready: false,
            enabled: false,
            bypassed: false,
        }));

    let ready = ready_condition(
        &phase,
        rollout.ready_count,
        total,
        rollout.current_tier,
        &now,
    );
    let mut status = MediaStackStatus {
        ready: phase == StackPhase::Ready,
        phase,
        current_tier: rollout.current_tier,
        total_apps: total,
        ready_apps: rollout.ready_count,
        app_statuses: rollout.app_statuses,
        conditions: Vec::new(),
        observed_generation: stack.metadata.generation.unwrap_or(0),
        tier_blocked_since,
    };
    status.set_condition(Condition::ok(
        "Valid",
        "Valid",
        TenantSafeMessage::new("Spec is valid"),
        &now,
    ));
    status.set_condition(stack_rejects::condition(&rollout.rejected, &now));
    status.set_condition(orphan_condition(stuck, &now));
    status.set_condition(ready);
    keep_transition_times(&mut status, stack);
    status
}

/// A new time on each pass would start the next reconcile at once (#1151).
fn keep_transition_times(status: &mut MediaStackStatus, stack: &MediaStack) {
    let prior = stack.status.as_ref().map_or(&[][..], |s| &s.conditions);
    status
        .conditions
        .iter_mut()
        .for_each(|c| c.keep_time(prior));
}

fn orphan_condition(stuck: &StuckOrphans, now: &str) -> Condition {
    if stuck.is_empty() {
        return Condition::ok(
            "OrphanCleanupHealthy",
            "NoStuckOrphans",
            TenantSafeMessage::new("no orphaned children awaiting PVC detach"),
            now,
        );
    }
    // A permission denial needs a manual fix, so it is named apart from a transient failure
    // (#610). A failed delete after a successful detach has its own text (#722).
    let causes: Vec<String> = [
        (
            &stuck.forbidden,
            "awaiting a manual permission fix (will not self-resolve on retry)",
        ),
        (&stuck.transient, "awaiting retry (may self-resolve)"),
        (
            &stuck.delete_failed,
            "whose delete failed after a successful PVC detach (will retry next reconcile)",
        ),
    ]
    .into_iter()
    .filter(|(children, _)| !children.is_empty())
    .map(|(children, cause)| format!("{} {cause}: {}", children.len(), children.join(", ")))
    .collect();
    Condition::fail(
        "OrphanCleanupHealthy",
        "PvcDetachFailed",
        TenantSafeMessage::new(format!(
            "{} orphaned child(ren) not yet cleaned up: {}",
            stuck.len(),
            causes.join("; ")
        )),
        now,
    )
}

fn ready_condition(
    phase: &StackPhase,
    ready: i32,
    total: i32,
    tier: Option<u8>,
    now: &str,
) -> Condition {
    let (reason, message) = match phase {
        StackPhase::Ready => ("AllAppsReady", format!("{ready}/{total} apps ready")),
        StackPhase::RollingOut => (
            "RollingOut",
            format!(
                "{ready}/{total} apps ready, rolling out tier {}",
                tier.unwrap_or(0)
            ),
        ),
        StackPhase::Degraded => (
            "Degraded",
            format!("{ready}/{total} apps ready (was fully ready)"),
        ),
        StackPhase::Pending => ("Pending", "No apps ready yet".to_string()),
    };
    let message = TenantSafeMessage::new(message);
    if *phase == StackPhase::Ready {
        Condition::ok("Ready", reason, message, now)
    } else {
        Condition::fail("Ready", reason, message, now)
    }
}

/// Set the `Valid` condition to false, and look again later.
pub(super) async fn report_invalid(
    stack: &MediaStack,
    client: &Client,
    (reason, message): expand::Refusal,
) -> Result<Action, Error> {
    let ns = stack.namespace().unwrap_or_else(|| "default".into());
    warn!(name = %stack.name_any(), reason, error = %message, "invalid MediaStack");
    // The app statuses of the last run stay, but the new spec is not rolled out.
    let mut status = stack.status.clone().unwrap_or_default();
    status.ready = false;
    if matches!(status.phase, StackPhase::Ready | StackPhase::RollingOut) {
        status.phase = StackPhase::Degraded;
    }
    // The tier timeout must not run while the stack is refused.
    status.current_tier = None;
    status.tier_blocked_since = None;
    status.set_condition(Condition::fail(
        "Ready",
        "InvalidSpec",
        TenantSafeMessage::new("The spec is not rolled out. See the Valid condition"),
        &chrono_now(),
    ));
    status.set_condition(Condition::fail(
        "Valid",
        reason,
        TenantSafeMessage::new(format!(
            "{message}. The stack is not reconciled until this is fixed"
        )),
        &chrono_now(),
    ));
    status.observed_generation = stack.metadata.generation.unwrap_or(0);
    keep_transition_times(&mut status, stack);
    patch_status(client, &ns, &stack.name_any(), &status).await?;
    increment_stack_reconcile_total("error");
    Ok(Action::requeue(Duration::from_secs(60)))
}

pub(super) async fn patch_status(
    client: &Client,
    ns: &str,
    name: &str,
    status: &MediaStackStatus,
) -> Result<(), Error> {
    let stacks = Api::<MediaStack>::namespaced(client.clone(), ns);
    let status_patch = serde_json::json!({
        "apiVersion": "servarr.dev/v1alpha1",
        "kind": "MediaStack",
        "status": status,
    });
    stacks
        .patch_status(
            name,
            &PatchParams::apply(FIELD_MANAGER).force(),
            &Patch::Apply(status_patch),
        )
        .await
        .map_err(stack_apply_error(format!("status of MediaStack {name}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_condition_with_the_same_status_keeps_its_time() {
        let condition =
            |time: &str| Condition::ok("Ready", "Ready", TenantSafeMessage::new("ready"), time);
        let mut stack = MediaStack::new("media", Default::default());
        stack.status = Some(MediaStackStatus {
            conditions: vec![condition("old")],
            ..Default::default()
        });
        let mut status = MediaStackStatus {
            conditions: vec![condition("new")],
            ..Default::default()
        };

        keep_transition_times(&mut status, &stack);

        assert_eq!(status.conditions[0].last_transition_time, "old");
    }

    proptest::proptest! {
        #[test]
        fn a_stack_is_ready_only_when_each_app_is(
            total in 0..6i32,
            ready in 0..6i32,
            was_ready: bool,
        ) {
            let ready = ready.min(total);

            let phase = phase_of(total, ready, was_ready);

            proptest::prop_assert_eq!(phase == StackPhase::Ready, total > 0 && ready == total);
            proptest::prop_assert_eq!(
                phase == StackPhase::Degraded,
                was_ready && ready < total
            );
        }

        #[test]
        fn the_tier_timer_stops_when_each_app_is_ready(total in 0..6i32, tier in 0..4u8) {
            let rollout = rollout::Rollout {
                ready_count: total,
                current_tier: Some(tier),
                ..Default::default()
            };

            proptest::prop_assert_eq!(blocked_since(&rollout, total, None, "now"), None);
        }
    }

    #[test]
    fn a_blocked_tier_keeps_its_timer_and_a_new_tier_starts_one() {
        let previous = MediaStackStatus {
            current_tier: Some(1),
            tier_blocked_since: Some("then".to_string()),
            ..Default::default()
        };
        let mut rollout = rollout::Rollout {
            current_tier: Some(1),
            ..Default::default()
        };

        let kept = blocked_since(&rollout, 2, Some(&previous), "now");
        rollout.current_tier = Some(2);
        let new = blocked_since(&rollout, 2, Some(&previous), "now");

        assert_eq!(
            (kept.as_deref(), new.as_deref()),
            (Some("then"), Some("now"))
        );
    }
}
