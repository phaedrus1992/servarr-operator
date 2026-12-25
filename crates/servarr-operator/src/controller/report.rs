//! Ask the running app for its state, sync it with the other apps, and write the status.

use super::*;

/// What the requeue interval depends on.
pub(super) struct Pending {
    pub(super) admin_creds: bool,
    pub(super) bootstrap_retries: [Option<Duration>; 2],
}

struct Health {
    health: Option<Condition>,
    update: Option<Condition>,
    admin_creds: Option<Condition>,
    queue_observed: Option<Condition>,
    health_warnings: Option<u32>,
    download_loops: Vec<Condition>,
}

struct Syncs {
    prowlarr: Option<Condition>,
    seerr: Option<Condition>,
    bazarr: Option<Condition>,
    subgen: Option<Condition>,
    maintainerr: Option<Condition>,
}

struct Bootstrapped {
    cleanuparr: cleanuparr_bootstrap::Outcome,
    cleanuparr_sync: Option<Condition>,
    cleanuparr_config: Option<Condition>,
    houndarr: houndarr_bootstrap::Outcome,
    houndarr_sync: Vec<Condition>,
}

struct Transmission {
    peer_check: PeerCheck,
    rpc_auth: Option<Condition>,
    settings: Option<Condition>,
    download_data: Option<Condition>,
}

type Access = Option<Result<TransmissionAccess, String>>;

pub(super) async fn update(
    pass: &Pass<'_>,
    restore: Option<Condition>,
    config_storage: Option<Condition>,
) -> Result<Pending, Error> {
    let access = transmission_client(pass).await;
    let health = check_health(pass, access.as_ref()).await;
    let backup = maybe_run_backup(
        pass.client,
        pass.app,
        &pass.recorder,
        &pass.obj_ref,
        pass.base_url_override(),
    )
    .await;
    let syncs = sync_apps(pass).await;
    let bootstrapped = bootstrap_apps(pass).await;
    let transmission = check_transmission(pass, access.as_ref()).await;
    let pending = Pending {
        // A sync that failed means that the app is not ready yet.
        admin_creds: health
            .admin_creds
            .as_ref()
            .is_some_and(|c| c.status != "True"),
        bootstrap_retries: [bootstrapped.cleanuparr.retry, bootstrapped.houndarr.retry],
    };
    tracing::debug!(name = %pass.name, "updating status");
    let conditions = assemble(
        (restore, config_storage),
        health,
        syncs,
        bootstrapped,
        transmission,
    );
    update_status(pass.client, pass.app, conditions, backup).await?;
    Ok(pending)
}

/// One client serves the health check and the download data check, so the pass reads the Secret
/// and does the session handshake once (#499).
async fn transmission_client(pass: &Pass<'_>) -> Access {
    if !transmission_health_check_enabled(pass.app) {
        return None;
    }
    let base_url = resolve_service_base_url(pass.app, &pass.ns, pass.base_url_override());
    Some(match base_url {
        Ok(url) => resolve_transmission_access(pass.client, pass.app, &pass.ns, &url).await,
        Err(e) => Err(e),
    })
}

async fn check_health(
    pass: &Pass<'_>,
    access: Option<&Result<TransmissionAccess, String>>,
) -> Health {
    let (client, app, url) = (pass.client, pass.app, pass.base_url_override());
    // The health check and the credential sync read the same api-key Secret (#525).
    let servarr = if servarr_api_key_needed(app) {
        Some(resolve_servarr_access(client, app, &pass.ns).await)
    } else {
        None
    };
    let (health, update) = check_api_health(client, app, url, access, servarr.as_ref()).await;
    // What the app reports about itself replaces the probe result, so one condition wins.
    let now = chrono_now();
    let observed = observation::observe_app(client, app, url, access, health.as_ref(), &now).await;
    let base_url = resolve_service_base_url(app, &pass.ns, url);
    let download_loops =
        download_loops::check_and_announce(client, app, base_url, &pass.recorder, &pass.obj_ref)
            .await;
    let admin_creds = sync_admin_credentials(client, app, url, access, servarr.as_ref()).await;
    Health {
        health: observed.health.or(health),
        update,
        admin_creds,
        queue_observed: observed.queue,
        health_warnings: observed.warnings,
        download_loops,
    }
}

async fn sync_apps(pass: &Pass<'_>) -> Syncs {
    let (client, app, ns, url) = (pass.client, pass.app, &pass.ns, pass.base_url_override());
    let (recorder, obj_ref) = (&pass.recorder, &pass.obj_ref);
    Syncs {
        prowlarr: sync_steps::maybe_sync_prowlarr(client, app, ns, recorder, obj_ref, url).await,
        seerr: sync_steps::maybe_sync_seerr(client, app, ns, recorder, obj_ref, url).await,
        bazarr: sync_steps::maybe_sync_bazarr(client, app, ns, url).await,
        subgen: sync_steps::maybe_sync_subgen(client, app, ns, url).await,
        maintainerr: sync_steps::maybe_sync_maintainerr(client, app, ns, url).await,
    }
}

const RATE_LIMITED: &str = "BootstrapRateLimited";

/// The condition and the wait of an app whose login still waits for a rate limit. The wait that
/// the reconcile gets is short enough for the other work of the app to run on time.
fn held_login(pass: &Pass<'_>, app_type: AppType) -> Option<(Condition, Duration)> {
    if pass.app.spec.app != app_type {
        return None;
    }
    let wait = pass
        .ctx
        .login_holds
        .remaining(pass.app.metadata.uid.as_deref()?)?;
    let condition = pass
        .app
        .status
        .as_ref()?
        .conditions
        .iter()
        .find(|c| c.condition_type == condition_types::BOOTSTRAP_READY)
        .filter(|c| c.reason == RATE_LIMITED)?;
    Some((condition.clone(), wait.min(bootstrap_common::RETRY_LATER)))
}

/// Start the wait of a rate-limited login.
fn hold_login(pass: &Pass<'_>, condition: &Option<Condition>, retry: &mut Option<Duration>) {
    let limited = condition.as_ref().is_some_and(|c| c.reason == RATE_LIMITED);
    if let (true, Some(wait), Some(uid)) = (limited, *retry, pass.app.metadata.uid.as_deref()) {
        pass.ctx.login_holds.hold(uid, wait);
        *retry = Some(wait.min(bootstrap_common::RETRY_LATER));
    }
}

/// The account bootstraps, and the writes that need their accounts (#785, #786).
///
/// The Cleanuparr settings follow the sync, which registers the *arr apps (#792).
async fn bootstrap_apps(pass: &Pass<'_>) -> Bootstrapped {
    let (client, app, ns, url) = (pass.client, pass.app, &pass.ns, pass.base_url_override());
    let cleanuparr = match held_login(pass, AppType::Cleanuparr) {
        Some((condition, wait)) => cleanuparr_bootstrap::Outcome {
            condition: Some(condition),
            ready: false,
            retry: Some(wait),
        },
        None => {
            let mut outcome = cleanuparr_bootstrap::run(client, app, url).await;
            hold_login(pass, &outcome.condition, &mut outcome.retry);
            outcome
        }
    };
    let cleanuparr_sync =
        sync_steps::maybe_sync_cleanuparr(client, app, ns, &cleanuparr, url).await;
    let cleanuparr_config = cleanuparr_settings::check(client, app, &cleanuparr, url).await;
    let houndarr = match held_login(pass, AppType::Houndarr) {
        Some((condition, wait)) => houndarr_bootstrap::Outcome {
            condition: Some(condition),
            ready: false,
            retry: Some(wait),
        },
        None => {
            let mut outcome = houndarr_bootstrap::run(client, app, url).await;
            hold_login(pass, &outcome.condition, &mut outcome.retry);
            outcome
        }
    };
    let houndarr_sync = sync_steps::maybe_sync_houndarr(client, app, ns, &houndarr, url).await;
    Bootstrapped {
        cleanuparr,
        cleanuparr_sync,
        cleanuparr_config,
        houndarr,
        houndarr_sync,
    }
}

async fn check_transmission(
    pass: &Pass<'_>,
    access: Option<&Result<TransmissionAccess, String>>,
) -> Transmission {
    let (client, app, ns) = (pass.client, pass.app, &pass.ns);
    let (recorder, obj_ref) = (&pass.recorder, &pass.obj_ref);
    let peer_check = peer_blocklist::check_peer_blocklist(client, app, ns, access).await;
    let rpc_auth = match resolve_service_base_url(app, ns, pass.base_url_override()) {
        Ok(url) => rpc_auth::check(app, &url, recorder, obj_ref, &chrono_now()).await,
        Err(e) => {
            warn!(name = %pass.name, error = %e, "cannot build the URL for the RPC authentication check");
            None
        }
    };
    let now = chrono_now();
    let settings = transmission_settings::check(app, access, recorder, obj_ref, &now).await;
    let download_data = check_download_client_health(app, recorder, obj_ref, access).await;
    Transmission {
        peer_check,
        rpc_auth,
        settings,
        download_data,
    }
}

fn assemble(
    (restore, config_storage): (Option<Condition>, Option<Condition>),
    health: Health,
    syncs: Syncs,
    bootstrapped: Bootstrapped,
    transmission: Transmission,
) -> StatusConditions {
    StatusConditions {
        health: health.health,
        update: health.update,
        admin_creds: health.admin_creds,
        queue_observed: health.queue_observed,
        health_warnings: health.health_warnings,
        download_loops: health.download_loops,
        prowlarr_sync: syncs.prowlarr,
        seerr_sync: syncs.seerr,
        bazarr_sync: syncs.bazarr,
        subgen_sync: syncs.subgen,
        maintainerr_sync: syncs.maintainerr,
        cleanuparr_sync: bootstrapped.cleanuparr_sync,
        cleanuparr_bootstrap: bootstrapped.cleanuparr.condition,
        cleanuparr_config: bootstrapped.cleanuparr_config,
        houndarr_sync: bootstrapped.houndarr_sync,
        houndarr_bootstrap: bootstrapped.houndarr.condition,
        peer_check: transmission.peer_check,
        rpc_auth: transmission.rpc_auth,
        transmission_settings: transmission.settings,
        download_data: transmission.download_data,
        restore,
        config_storage,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_rate_limited_login_waits_without_delaying_the_other_work() {
        let config = kube::Config::new("http://127.0.0.1:1".parse().expect("uri"));
        let ctx = Context::for_test(Client::try_from(config).expect("client"));
        let mut app = ServarrApp::new("houndarr", Default::default());
        app.spec.app = AppType::Houndarr;
        app.metadata.uid = Some("uid-h".into());
        let pass = Pass::new(&app, &ctx);
        let limited = Some(Condition::fail(
            condition_types::BOOTSTRAP_READY,
            RATE_LIMITED,
            servarr_api::TenantSafeMessage::new("wait"),
            "t",
        ));
        let mut retry = Some(Duration::from_secs(3600));

        hold_login(&pass, &limited, &mut retry);

        assert_eq!(retry, Some(bootstrap_common::RETRY_LATER));
        assert!(held_login(&pass, AppType::Cleanuparr).is_none());
        assert!(held_login(&pass, AppType::Houndarr).is_none(), "no status");
        let mut held = app.clone();
        held.status = Some(servarr_crds::ServarrAppStatus {
            conditions: limited.clone().into_iter().collect(),
            ..Default::default()
        });
        let pass = Pass::new(&held, &ctx);
        let (condition, wait) = held_login(&pass, AppType::Houndarr).expect("held");
        assert_eq!(condition.reason, RATE_LIMITED);
        assert_eq!(wait, bootstrap_common::RETRY_LATER);
    }
}
