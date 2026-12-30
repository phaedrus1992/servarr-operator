use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImageSpec {
    #[serde(default)]
    pub repository: String,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub digest: String,
    #[serde(default = "default_pull_policy")]
    pub pull_policy: String,
}

fn default_pull_policy() -> String {
    "IfNotPresent".to_string()
}

impl ImageSpec {
    /// Fill empty fields from `defaults`. A user may pin only `tag` (or only
    /// `repository`); the unset half then inherits the app's compiled default
    /// instead of producing a broken `repo:` / `:tag` reference (#38).
    pub fn merge_with(self, defaults: &ImageSpec) -> ImageSpec {
        ImageSpec {
            repository: if self.repository.is_empty() {
                defaults.repository.clone()
            } else {
                self.repository
            },
            tag: if self.tag.is_empty() {
                defaults.tag.clone()
            } else {
                self.tag
            },
            // `digest` and `pull_policy` pass through unchanged: compiled
            // defaults always leave `digest` empty (no fallback to inherit) and
            // `pull_policy` carries its own serde default, so it is never empty.
            digest: self.digest,
            pull_policy: self.pull_policy,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GatewaySpec {
    /// Whether the gateway is enabled. When omitted, inherits from StackDefaults;
    /// if no defaults are set, defaults to false for standalone ServarrApps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_type: Option<RouteType>,
    #[serde(default)]
    pub parent_refs: Vec<GatewayParentRef>,
    #[serde(default)]
    pub hosts: Vec<String>,
    /// TLS configuration. When enabled, the controller creates a cert-manager
    /// Certificate and uses a TCPRoute instead of an HTTPRoute.
    #[serde(default)]
    pub tls: Option<TlsSpec>,
}

impl GatewaySpec {
    pub fn is_enabled(&self) -> bool {
        self.enabled.unwrap_or(false)
    }

    /// Returns the effective route_type for the given app type. SshBastion and
    /// FileServer are always Tcp — SSH is a raw TCP protocol, so HTTPRoute can never carry it.
    /// All other app types use the configured `route_type`, defaulting to Http.
    /// Issue #49: prevent HTTPRoute from being silently built for a bastion.
    pub fn effective_route_type(&self, app: &super::AppType) -> RouteType {
        match app {
            super::AppType::SshBastion | super::AppType::FileServer => RouteType::Tcp,
            _ => self.route_type.clone().unwrap_or(RouteType::Http),
        }
    }

    /// Merge per-app gateway spec with stack defaults. Per-app fields win when
    /// explicitly set; absent fields fall back to the defaults.
    pub fn merge_with(self, defaults: &GatewaySpec) -> GatewaySpec {
        GatewaySpec {
            enabled: Some(self.enabled.unwrap_or_else(|| defaults.is_enabled())),
            route_type: self.route_type.or_else(|| defaults.route_type.clone()),
            parent_refs: if self.parent_refs.is_empty() {
                defaults.parent_refs.clone()
            } else {
                self.parent_refs
            },
            hosts: self.hosts,
            tls: match (self.tls, &defaults.tls) {
                (Some(user_tls), Some(default_tls)) => Some(user_tls.merge_with(default_tls)),
                (Some(user_tls), None) => Some(user_tls),
                (None, default_tls) => default_tls.clone(),
            },
        }
    }
}

/// TLS termination via cert-manager.
///
/// When `enabled` is true the operator creates a cert-manager `Certificate`
/// resource referencing the given `cert_issuer` and switches the route type
/// from HTTPRoute to TCPRoute for TLS pass-through.
#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TlsSpec {
    /// Whether TLS is enabled.
    #[serde(default)]
    pub enabled: bool,
    /// Name of the cert-manager ClusterIssuer or Issuer to use.
    #[serde(default)]
    pub cert_issuer: String,
    /// Override for the TLS Secret name. If omitted, derived from the app name.
    #[serde(default)]
    pub secret_name: Option<String>,
}

impl TlsSpec {
    fn merge_with(self, defaults: &TlsSpec) -> TlsSpec {
        TlsSpec {
            enabled: self.enabled,
            cert_issuer: if self.cert_issuer.is_empty() {
                defaults.cert_issuer.clone()
            } else {
                self.cert_issuer
            },
            secret_name: self.secret_name.or_else(|| defaults.secret_name.clone()),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
pub enum RouteType {
    #[default]
    Http,
    Tcp,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GatewayParentRef {
    pub name: String,
    #[serde(default)]
    pub namespace: String,
    #[serde(default)]
    pub section_name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServiceSpec {
    #[serde(default = "default_service_type")]
    pub service_type: String,
    pub ports: Vec<ServicePort>,
}

impl ServiceSpec {
    /// The port of each URL to the app: the first one of the Service.
    ///
    /// The webhook refuses an empty list, and Kubernetes refuses a Service with no port. The
    /// fallback is for an app that neither of them checks.
    #[must_use]
    pub fn url_port(&self) -> i32 {
        self.ports.first().map_or(80, |p| p.port)
    }
}

fn default_service_type() -> String {
    "ClusterIP".to_string()
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServicePort {
    pub name: String,
    pub port: i32,
    #[serde(default = "default_protocol")]
    pub protocol: String,
    #[serde(default)]
    pub container_port: Option<i32>,
    #[serde(default)]
    pub host_port: Option<i32>,
}

fn default_protocol() -> String {
    "TCP".to_string()
}

/// Security profile for the container.
///
/// `profileType` selects the security model:
/// - `LinuxServer` (default): s6-overlay images needing CHOWN/SETGID/SETUID.
///   Uses `user`/`group` for PUID/PGID env vars and fsGroup.
/// - `NonRoot`: Images that run as a non-root user natively.
///   Uses `user`/`group` for runAsUser/runAsGroup/fsGroup.
/// - `Custom`: Full control over security context fields.
///   Uses all fields including capabilities, readOnlyRootFilesystem, etc.
#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecurityProfile {
    #[serde(default)]
    pub profile_type: SecurityProfileType,
    #[serde(default = "default_uid")]
    pub user: i64,
    #[serde(default = "default_uid")]
    pub group: i64,
    /// Override runAsNonRoot. Derived from profile_type if not set.
    #[serde(default)]
    pub run_as_non_root: Option<bool>,
    /// Override readOnlyRootFilesystem (default: false).
    #[serde(default)]
    pub read_only_root_filesystem: Option<bool>,
    /// Override allowPrivilegeEscalation (default: false).
    #[serde(default)]
    pub allow_privilege_escalation: Option<bool>,
    /// Additional Linux capabilities to add.
    #[serde(default)]
    pub capabilities_add: Vec<String>,
    /// Linux capabilities to drop (default: ["ALL"] for LinuxServer/NonRoot).
    #[serde(default)]
    pub capabilities_drop: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
pub enum SecurityProfileType {
    #[default]
    LinuxServer,
    NonRoot,
    Custom,
}

/// Default UID/GID (nobody/nogroup) used across security profiles, `AppDefaults`,
/// and cross-crate by `servarr-resources` config builders that fall back when a
/// `ServarrApp` doesn't override uid/gid (#223). A single source of truth so the
/// two crates cannot silently drift apart.
pub const DEFAULT_UID: i64 = 65534;
pub const DEFAULT_GID: i64 = 65534;

fn default_uid() -> i64 {
    DEFAULT_UID
}

impl SecurityProfile {
    pub fn linux_server(user: i64, group: i64) -> Self {
        Self {
            profile_type: SecurityProfileType::LinuxServer,
            user,
            group,
            ..Default::default()
        }
    }

    pub(crate) fn non_root(user: i64, group: i64) -> Self {
        Self {
            profile_type: SecurityProfileType::NonRoot,
            user,
            group,
            ..Default::default()
        }
    }

    pub fn custom() -> Self {
        Self {
            profile_type: SecurityProfileType::Custom,
            ..Default::default()
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResourceRequirements {
    #[serde(default)]
    pub limits: ResourceList,
    #[serde(default)]
    pub requests: ResourceList,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResourceList {
    #[serde(default)]
    pub cpu: String,
    #[serde(default)]
    pub memory: String,
}

impl ResourceRequirements {
    /// Each value of `self` wins. An empty value takes the value of `base` (#1087).
    #[must_use]
    pub fn merge_with(&self, base: &Self) -> Self {
        Self {
            limits: self.limits.merge_with(&base.limits),
            requests: self.requests.merge_with(&base.requests),
        }
    }
}

impl ResourceList {
    fn merge_with(&self, base: &Self) -> Self {
        let pick = |own: &String, other: &String| if own.is_empty() { other } else { own }.clone();
        Self {
            cpu: pick(&self.cpu, &base.cpu),
            memory: pick(&self.memory, &base.memory),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProbeSpec {
    #[serde(default)]
    pub liveness: ProbeConfig,
    #[serde(default)]
    pub readiness: ProbeConfig,
}

#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProbeConfig {
    /// `None` inherits the app default. An explicit value overrides it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_type: Option<ProbeType>,
    #[serde(default)]
    pub path: String,
    /// Command to run for Exec probes. Ignored for Http/Tcp probe types.
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default = "default_initial_delay")]
    pub initial_delay_seconds: i32,
    #[serde(default = "default_period")]
    pub period_seconds: i32,
    #[serde(default = "default_timeout")]
    pub timeout_seconds: i32,
    #[serde(default = "default_failure_threshold")]
    pub failure_threshold: i32,
}

impl Default for ProbeConfig {
    fn default() -> Self {
        Self {
            probe_type: None,
            path: "/".to_string(),
            command: Vec::new(),
            initial_delay_seconds: 30,
            period_seconds: 10,
            timeout_seconds: 5,
            failure_threshold: 5,
        }
    }
}

impl ProbeConfig {
    fn merge_with(self, defaults: &ProbeConfig) -> ProbeConfig {
        ProbeConfig {
            probe_type: self.probe_type.or(defaults.probe_type),
            path: if self.path.is_empty() {
                defaults.path.clone()
            } else {
                self.path
            },
            command: if self.command.is_empty() {
                defaults.command.clone()
            } else {
                self.command
            },
            initial_delay_seconds: if self.initial_delay_seconds == 0 {
                defaults.initial_delay_seconds
            } else {
                self.initial_delay_seconds
            },
            period_seconds: if self.period_seconds == 0 {
                defaults.period_seconds
            } else {
                self.period_seconds
            },
            timeout_seconds: if self.timeout_seconds == 0 {
                defaults.timeout_seconds
            } else {
                self.timeout_seconds
            },
            failure_threshold: if self.failure_threshold == 0 {
                defaults.failure_threshold
            } else {
                self.failure_threshold
            },
        }
    }
}

impl ProbeSpec {
    pub fn merge_with(self, defaults: &ProbeSpec) -> ProbeSpec {
        ProbeSpec {
            liveness: self.liveness.merge_with(&defaults.liveness),
            readiness: self.readiness.merge_with(&defaults.readiness),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, JsonSchema)]
pub enum ProbeType {
    #[default]
    Http,
    Tcp,
    Exec,
}

fn default_initial_delay() -> i32 {
    30
}
fn default_period() -> i32 {
    10
}
/// Shared by `http_probes()`/`tcp_probes()` for the readiness probe's period,
/// kept separate from `default_period()` (liveness) so the two can diverge
/// without call sites hardcoding either value independently (#221).
pub(crate) fn default_readiness_period() -> i32 {
    5
}
fn default_timeout() -> i32 {
    5
}
fn default_failure_threshold() -> i32 {
    5
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EnvVar {
    pub name: String,
    pub value: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NodeScheduling {
    #[serde(default)]
    pub node_selector: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    #[schemars(schema_with = "json_object_array_schema")]
    pub tolerations: Vec<serde_json::Value>,
    #[serde(default)]
    #[schemars(schema_with = "json_object_schema")]
    pub affinity: Option<serde_json::Value>,
}

pub(crate) fn default_true() -> bool {
    true
}

/// Configuration for the generated NetworkPolicy.
///
/// Controls egress rules (DNS, internet, private CIDRs) and ingress
/// from the gateway namespace. When omitted, the operator creates a
/// basic ingress-only policy on the app ports.
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NetworkPolicyConfig {
    /// Allow pods in the same namespace to reach this app (default: true).
    #[serde(default = "default_true")]
    pub allow_same_namespace: bool,
    /// Allow egress to kube-system DNS (UDP/TCP 53) (default: true).
    #[serde(default = "default_true")]
    pub allow_dns: bool,
    /// Allow egress to the public internet (default: false).
    #[serde(default)]
    pub allow_internet_egress: bool,
    /// CIDR blocks to deny in egress (e.g. RFC 1918 ranges).
    #[serde(default)]
    pub denied_cidr_blocks: Vec<String>,
    /// Arbitrary additional egress rules (raw NetworkPolicyEgressRule JSON).
    #[serde(default)]
    #[schemars(schema_with = "json_object_array_schema")]
    pub custom_egress_rules: Vec<serde_json::Value>,
}

impl Default for NetworkPolicyConfig {
    fn default() -> Self {
        Self {
            allow_same_namespace: default_true(),
            allow_dns: default_true(),
            allow_internet_egress: false,
            denied_cidr_blocks: Vec::new(),
            custom_egress_rules: Vec::new(),
        }
    }
}

/// Configuration for API-driven health checks.
#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApiHealthCheckSpec {
    /// Whether API health checking is enabled.
    #[serde(default)]
    pub enabled: bool,
    /// How often (in seconds) to poll the app API for health. Defaults to 60.
    #[serde(default)]
    pub interval_seconds: Option<u32>,
    /// Whether the Transmission download-client health check may delete torrent entries
    /// confirmed to still be missing their on-disk data after a Transmission-side re-verify.
    /// On-disk data is never deleted by this flag -- only Transmission's bookkeeping entry
    /// for the torrent is removed.
    ///
    /// This is a separate, destructive opt-in from `enabled`, deliberately not named
    /// `autoRemove` (unlike this CRD's other `autoRemove` sync fields, which default to
    /// `true` and mean "deregister on CR delete" -- a materially different, reversible
    /// operation): an app that already had `apiHealthCheck.enabled: true` set before this flag
    /// existed must not start deleting torrent entries on its next reconcile without explicit
    /// consent. Detection, the `DownloadDataHealthy` condition, and the `DownloadDataMissing`
    /// Event still fire under `enabled` alone; only the `torrent-remove` call requires this
    /// flag too. Defaults to `false`. No effect on non-Transmission apps.
    #[serde(default)]
    pub auto_remove_orphaned_torrents: bool,
}

/// Backup configuration for the app.
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackupSpec {
    /// Whether automated backups are enabled.
    #[serde(default)]
    pub enabled: bool,
    /// Cron expression for backup schedule (e.g. "0 3 * * *").
    #[serde(default)]
    pub schedule: String,
    /// Number of backups to retain.
    #[serde(default = "default_retention_count")]
    pub retention_count: u32,
}

fn default_retention_count() -> u32 {
    5
}

impl Default for BackupSpec {
    fn default() -> Self {
        Self {
            enabled: false,
            schedule: String::new(),
            retention_count: default_retention_count(),
        }
    }
}

/// GPU device passthrough configuration.
///
/// When set, the corresponding GPU device plugin resource is added
/// to the container's resource limits and requests.
#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GpuSpec {
    /// NVIDIA GPU count (adds `nvidia.com/gpu` resource limit+request).
    #[serde(default)]
    pub nvidia: Option<i32>,
    /// Intel iGPU count (adds `gpu.intel.com/i915` resource limit+request).
    #[serde(default)]
    pub intel: Option<i32>,
    /// AMD GPU count (adds `amd.com/gpu` resource limit+request).
    #[serde(default)]
    pub amd: Option<i32>,
}

/// Configuration for Prowlarr cross-app synchronization.
///
/// When enabled on a Prowlarr-type ServarrApp, the operator discovers
/// Sonarr/Radarr/Lidarr instances in the target namespace and registers
/// them as applications in Prowlarr for indexer sync.
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProwlarrSyncSpec {
    /// Whether Prowlarr sync is enabled.
    #[serde(default)]
    pub enabled: bool,
    /// Namespace to discover apps in. Defaults to the Prowlarr CR's namespace.
    #[serde(default)]
    pub namespace_scope: Option<String>,
    /// Whether to remove apps from Prowlarr when their CRs are deleted.
    #[serde(default = "default_true")]
    pub auto_remove: bool,
}

impl Default for ProwlarrSyncSpec {
    fn default() -> Self {
        Self {
            enabled: false,
            namespace_scope: None,
            auto_remove: default_true(),
        }
    }
}

/// Configuration for Seerr cross-app synchronization.
///
/// When enabled on a Seerr-type ServarrApp, the operator discovers
/// Sonarr/Radarr instances in the target namespace and registers them as
/// servers in Seerr with correct `is4k`/`isDefault` flags.
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SeerrSyncSpec {
    /// Whether Seerr sync is enabled.
    #[serde(default)]
    pub enabled: bool,
    /// Namespace to discover apps in. Defaults to the Seerr CR's namespace.
    #[serde(default)]
    pub namespace_scope: Option<String>,
    /// Whether to remove servers from Seerr when their CRs are deleted.
    #[serde(default = "default_true")]
    pub auto_remove: bool,
}

impl Default for SeerrSyncSpec {
    fn default() -> Self {
        Self {
            enabled: false,
            namespace_scope: None,
            auto_remove: default_true(),
        }
    }
}

/// Sync spec for Bazarr → Sonarr/Radarr integration.
///
/// When enabled on a Bazarr-type ServarrApp, the operator discovers
/// Sonarr/Radarr instances in the target namespace and registers them
/// in Bazarr for subtitle management.
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BazarrSyncSpec {
    /// Enable Bazarr cross-app sync.
    #[serde(default)]
    pub enabled: bool,
    /// Namespace to discover companion apps in. Defaults to Bazarr's own namespace.
    #[serde(default)]
    pub namespace_scope: Option<String>,
    /// Remove Sonarr/Radarr registrations from Bazarr when their CRs disappear.
    #[serde(default = "default_true")]
    pub auto_remove: bool,
}

impl Default for BazarrSyncSpec {
    fn default() -> Self {
        Self {
            enabled: false,
            namespace_scope: None,
            auto_remove: default_true(),
        }
    }
}

/// Sync spec for Subgen → Jellyfin integration.
///
/// When enabled on a Subgen-type ServarrApp, the operator discovers
/// Jellyfin instances in the target namespace and registers them in
/// Subgen for subtitle generation.
#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SubgenSyncSpec {
    /// Enable Subgen cross-app sync with Jellyfin.
    #[serde(default)]
    pub enabled: bool,
    /// The operator refuses a namespace other than the one of Subgen, because the pod reads the
    /// Jellyfin API key from a Secret of its own namespace.
    #[serde(default)]
    pub namespace_scope: Option<String>,
}

/// Sync spec for Maintainerr → Sonarr/Radarr/Seerr/Tautulli/Plex integration.
///
/// When enabled on a Maintainerr-type ServarrApp, the operator discovers
/// Sonarr, Radarr, Seerr, Tautulli, and Plex instances in the target
/// namespace and registers them in Maintainerr for media management.
#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MaintainerrSyncSpec {
    /// Enable Maintainerr cross-app sync.
    #[serde(default)]
    pub enabled: bool,
    /// Namespace to discover companion apps in. Defaults to Maintainerr's own namespace.
    #[serde(default)]
    pub namespace_scope: Option<String>,
    /// Remove a registration that the operator made when its app is gone. On when absent.
    #[serde(default)]
    pub auto_remove: Option<bool>,
    /// Name of the secret containing the Plex authentication token (key: `plex-token`).
    /// Optional; if provided, the operator will configure Plex in Maintainerr.
    #[serde(default)]
    pub plex_token_secret: Option<String>,
}

/// Sync spec for Cleanuparr → Sonarr/Radarr/Lidarr/Readarr integration.
///
/// When enabled on a Cleanuparr-type ServarrApp, the operator discovers *arr
/// instances in the target namespace and registers them in Cleanuparr via its
/// JSON `ArrConfigController` API. Reuses the generic `spec.apiKeySecret` +
/// `ensure_api_key_secret` mechanism already used by Maintainerr — no
/// Cleanuparr-specific credential field is needed.
#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CleanuparrSyncSpec {
    /// Enable Cleanuparr cross-app sync.
    #[serde(default)]
    pub enabled: bool,
    /// Namespace to discover companion apps in. Defaults to Cleanuparr's own namespace.
    #[serde(default)]
    pub namespace_scope: Option<String>,
    /// Remove a registration that the operator made when its app is gone. On when absent.
    #[serde(default)]
    pub auto_remove: Option<bool>,
    /// Register Transmission apps as Cleanuparr download clients.
    #[serde(default)]
    pub download_clients: Option<super::CleanuparrDownloadClientsSpec>,
}

/// Sync spec for Houndarr → Sonarr/Radarr/Lidarr/Readarr integration.
///
/// Houndarr has no JSON registration API — the operator logs in as the admin
/// account's username/password and drives its session/CSRF-protected settings
/// form instead (see `HoundarrClient`).
///
/// The login Secret comes from one of two references (#786). The generic
/// `spec.adminCredentials.secretName` wins; this spec's
/// `admin_credentials_secret` is the legacy fallback for installations that
/// predate the generic reference. See
/// [`ServarrAppSpec::houndarr_admin_secret`](super::ServarrAppSpec::houndarr_admin_secret).
#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HoundarrSyncSpec {
    /// Enable Houndarr cross-app sync.
    #[serde(default)]
    pub enabled: bool,
    /// Namespace to discover companion apps in. Defaults to Houndarr's own namespace.
    #[serde(default)]
    pub namespace_scope: Option<String>,
    /// Remove a registration that the operator made when its app is gone. On when absent.
    #[serde(default)]
    pub auto_remove: Option<bool>,
    /// Legacy admin login Secret (keys: `username`, `password`) for the
    /// session-cookie login `HoundarrClient` performs. Same Secret shape as the
    /// admin-credentials pattern (`docs/admin-credentials.md`).
    ///
    /// Optional: the generic `spec.adminCredentials.secretName` is preferred
    /// when set (#786). Setting both to different names is a validation error.
    #[serde(default)]
    pub admin_credentials_secret: Option<String>,
    /// Search modes of new and managed instances. All modes are on for a new instance
    /// when absent.
    #[serde(default)]
    pub search_defaults: Option<super::HoundarrSearchDefaults>,
    /// Take over Houndarr instances that exist by name but that the operator did not
    /// create (#924). When false, such instances stay unmanaged and the operator
    /// reports `ExistingRegistrationUnmanaged`. Adoption also needs an exact
    /// name/type/URL match and a unique upstream instance ID. An instance of a
    /// registration that the operator started and did not record is adopted also
    /// when false, unless Houndarr refused that registration.
    #[serde(default)]
    pub adopt_existing_registrations: bool,
}

/// Reference to a user-created Kubernetes Secret containing admin credentials.
///
/// The operator reads but never creates or owns this secret. It must have
/// `username` and `password` keys.
#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminCredentialsSpec {
    /// Name of a Kubernetes Secret containing `username` and `password` keys.
    pub secret_name: String,
}

fn json_object_schema(_gen: &mut SchemaGenerator) -> Schema {
    json_schema!({ "type": "object", "x-kubernetes-preserve-unknown-fields": true })
}

fn json_object_array_schema(_gen: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": "array",
        "items": { "type": "object", "x-kubernetes-preserve-unknown-fields": true }
    })
}
