pub mod bazarr;
mod bounded_body;
pub mod cleanuparr;
mod client;
pub mod cross_app_sync;
pub mod health;
pub mod houndarr;
pub mod jellyfin;
pub mod k8s;
pub mod maintainerr;
pub mod plex;
pub mod prowlarr;
mod redirect;
mod retry_after;
pub mod sabnzbd;
mod sdk;
pub mod seerr;
pub mod servarr_v3;
pub mod tautulli;
mod tenant_safe_message;
#[cfg(test)]
mod test_support;
pub mod transmission;

pub use bazarr::BazarrClient;
pub use cleanuparr::{
    AuthStatus, CleanuparrBootstrap, CleanuparrClient, ConfigSection, CreateOutcome,
    DownloadClientSettings, LoginOutcome, RuleKind, SavedDownloadClient, SessionToken,
    validate_account,
};
pub use client::{ApiError, HttpClient};
pub use cross_app_sync::{CrossAppSync, ListEntries, RegisteredArrInstance, RegisteredEntry};
pub use health::HealthCheck;
pub use houndarr::{
    HoundarrBootstrap, HoundarrClient, HoundarrCreateOutcome, HoundarrLoginOutcome,
    HoundarrSearchModes, HoundarrSetupStatus, InstanceForm, RegisteredInstance, SearchModeFlags,
    validate_account as validate_houndarr_account,
};
pub use jellyfin::JellyfinClient;
pub use k8s::{SecretError, read_secret_key, read_secret_keys};
pub use maintainerr::MaintainerrClient;
pub use plex::PlexClient;
pub use prowlarr::ProwlarrClient;
pub use sabnzbd::SabnzbdClient;
pub use seerr::SeerrClient;
pub use servarr_v3::{
    AppKind, BackupRun, HealthCheckResult, HistoryRecord, LOOPING_TAG_LABEL, QUEUE_STATES,
    QUEUE_STATUSES, QueueCounts, ServarrClient,
};
pub use tautulli::TautulliClient;
pub use tenant_safe_message::TenantSafeMessage;
pub use transmission::{
    BasicCredentials, DeleteLocalData, SessionInfo, TorrentInfo, TransmissionClient,
};
