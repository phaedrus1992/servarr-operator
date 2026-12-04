use indexmap::IndexMap;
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
pub struct PvcVolume {
    pub name: String,
    pub mount_path: String,
    #[serde(default = "default_access_mode")]
    pub access_mode: String,
    #[serde(default = "default_pvc_size")]
    pub size: String,
    #[serde(default)]
    pub storage_class: String,
    /// Name of a pre-existing PVC to use instead of creating one.
    ///
    /// When set, the operator mounts this PVC directly and skips creating
    /// the normally-generated `{app}-{name}` PVC. Useful when migrating
    /// from a prior install that used different PVC naming conventions.
    #[serde(default)]
    pub existing_claim_name: Option<String>,
}

fn default_access_mode() -> String {
    "ReadWriteOnce".to_string()
}

fn default_pvc_size() -> String {
    "1Gi".to_string()
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NfsMount {
    pub name: String,
    pub server: String,
    pub path: String,
    pub mount_path: String,
    #[serde(default)]
    pub read_only: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PersistenceSpec {
    #[serde(default)]
    pub volumes: Vec<PvcVolume>,
    #[serde(default)]
    pub nfs_mounts: Vec<NfsMount>,
    /// Names of compiled default volumes (see
    /// `AppDefaults::resolve_persistence`) this override intentionally
    /// removes rather than replaces. Without this, `resolve_persistence`
    /// always restores any default volume a whole-list-replace override
    /// drops (#367), so there was previously no way to say "I mean to drop
    /// this one" (#376). An explicit override that re-lists the same name in
    /// `volumes` still wins over the tombstone.
    #[serde(default)]
    pub removed_default_volumes: Vec<String>,
}

impl PersistenceSpec {
    /// Merge `self` (override/higher-priority) with `base` (fallback layer).
    /// Unified convention: receiver wins, argument is the fallback.
    ///
    /// - PVC volumes: `self.volumes` replaces entirely when non-empty; base
    ///   volumes are used when `self.volumes` is empty.
    /// - NFS mounts: additive, deduplicated by name (`self` wins on conflict).
    /// - `removed_default_volumes`: additive (union), not receiver-wins — a
    ///   tombstone is a removal policy that must survive either layer setting it.
    pub fn merge_with(&self, base: &PersistenceSpec) -> PersistenceSpec {
        let volumes = if self.volumes.is_empty() {
            base.volumes.clone()
        } else {
            self.volumes.clone()
        };

        let mut nfs_map: IndexMap<String, NfsMount> = IndexMap::new();
        for m in &base.nfs_mounts {
            nfs_map.insert(m.name.clone(), m.clone());
        }
        for m in &self.nfs_mounts {
            nfs_map.insert(m.name.clone(), m.clone());
        }

        // A tombstone is a removal policy, not an overridable value — union
        // rather than replace, so a stack-level tombstone survives a member
        // app that also sets its own persistence override (#386). Dedupe
        // against both layers, not just the incoming one — either layer's own
        // list may already repeat a name (e.g. a CR spec listing the same
        // volume twice), and a "union" must still be a set (#401).
        let mut removed_default_volumes: Vec<String> = Vec::new();
        for name in base
            .removed_default_volumes
            .iter()
            .chain(self.removed_default_volumes.iter())
        {
            if !removed_default_volumes.contains(name) {
                removed_default_volumes.push(name.clone());
            }
        }

        PersistenceSpec {
            volumes,
            nfs_mounts: nfs_map.into_values().collect(),
            removed_default_volumes,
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

    /// Returns the effective route_type for the given app type. SshBastion is
    /// always Tcp — SSH is a raw TCP protocol, so HTTPRoute can never carry it.
    /// All other app types use the configured `route_type`, defaulting to Http.
    /// Issue #49: prevent HTTPRoute from being silently built for a bastion.
    pub fn effective_route_type(&self, app: &super::AppType) -> RouteType {
        match app {
            super::AppType::SshBastion => RouteType::Tcp,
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

    pub fn non_root(user: i64, group: i64) -> Self {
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
    #[serde(default)]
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

fn default_true() -> bool {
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
    /// Namespace to discover Jellyfin in. Defaults to Subgen's own namespace.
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
}

/// Sync spec for Houndarr → Sonarr/Radarr/Lidarr/Readarr integration.
///
/// Houndarr has no JSON registration API — the operator logs in as
/// `admin_credentials_secret`'s username/password and drives its
/// session/CSRF-protected settings form instead (see `HoundarrClient`).
/// Required, not optional like the other sync specs' `namespace_scope`: the
/// client cannot function without a login.
#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HoundarrSyncSpec {
    /// Enable Houndarr cross-app sync.
    #[serde(default)]
    pub enabled: bool,
    /// Namespace to discover companion apps in. Defaults to Houndarr's own namespace.
    #[serde(default)]
    pub namespace_scope: Option<String>,
    /// Secret holding Houndarr's own admin login (keys: `username`, `password`),
    /// needed for the session-cookie login `HoundarrClient` performs. Same
    /// Secret shape as the existing admin-credentials pattern
    /// (`docs/admin-credentials.md`).
    pub admin_credentials_secret: String,
}

/// Configuration for the in-cluster NFS server deployed by the MediaStack operator.
///
/// By default (when this field is absent or `enabled` is true), the operator
/// deploys an in-cluster NFS server backed by a PVC and auto-injects NFS mounts
/// into every app in the stack.
///
/// Set `enabled: false` to disable the in-cluster server entirely, or set
/// `externalServer` to use your own NFS server instead of deploying one.
/// Setting `externalServer` implicitly disables the in-cluster server.
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NfsServerSpec {
    /// Deploy an in-cluster NFS server. Defaults to true. Ignored when
    /// `externalServer` is set.
    #[serde(default = "default_true")]
    pub enabled: bool,

    /// Size of the PVC backing the in-cluster NFS server. Defaults to "1Ti".
    #[serde(default = "default_nfs_storage_size")]
    pub storage_size: String,

    /// Storage class for the NFS server PVC. If omitted, uses the cluster default.
    #[serde(default)]
    pub storage_class: Option<String>,

    /// Image override for the NFS server container.
    #[serde(default)]
    pub image: Option<ImageSpec>,

    /// Subpath within the NFS share for movies, and the container mount path.
    /// Defaults to "/movies".
    ///
    /// For in-cluster NFS the server-side path equals `moviesPath` (the
    /// in-cluster export root is `/nfsshare` with `fsid=0`, so `/movies` is
    /// the full server path).
    /// For external NFS the server-side path is `{externalPath}{moviesPath}`.
    #[serde(default = "default_movies_path")]
    pub movies_path: String,

    /// Subpath within the NFS share for TV shows, and the container mount path.
    /// Defaults to "/tv".
    #[serde(default = "default_tv_path")]
    pub tv_path: String,

    /// Subpath within the NFS share for music, and the container mount path.
    /// Defaults to "/music".
    #[serde(default = "default_music_path")]
    pub music_path: String,

    /// Subpath for 4K movies (used when split4k is enabled). Defaults to "/movies-4k".
    /// The 4K Radarr instance mounts this path at the same container path as the
    /// standard instance (`moviesPath`), so app configuration is unchanged.
    #[serde(default = "default_movies_4k_path")]
    pub movies_4k_path: String,

    /// Subpath for 4K TV shows (used when split4k is enabled). Defaults to "/tv-4k".
    /// The 4K Sonarr instance mounts this at the same container path as the standard
    /// instance (`tvPath`), so app configuration is unchanged.
    #[serde(default = "default_tv_4k_path")]
    pub tv_4k_path: String,

    /// Address of an external NFS server to use instead of deploying one in-cluster.
    /// When set, no NFS server resources are created and this address is used for
    /// all auto-injected NFS mounts. Mutually exclusive with `enabled: true`.
    #[serde(default)]
    pub external_server: Option<String>,

    /// Root export path on the external NFS server. Defaults to "/". The media
    /// subpath fields (`moviesPath`, `tvPath`, etc.) are appended to this root
    /// to form the NFS server-side path (e.g. `/volume1` + `/movies` = `/volume1/movies`).
    #[serde(default = "default_external_path")]
    pub external_path: String,
}

impl Default for NfsServerSpec {
    fn default() -> Self {
        Self {
            enabled: true,
            storage_size: default_nfs_storage_size(),
            storage_class: None,
            image: None,
            movies_path: default_movies_path(),
            tv_path: default_tv_path(),
            music_path: default_music_path(),
            movies_4k_path: default_movies_4k_path(),
            tv_4k_path: default_tv_4k_path(),
            external_server: None,
            external_path: default_external_path(),
        }
    }
}

impl NfsServerSpec {
    /// Returns true if an in-cluster NFS server should be deployed.
    pub fn deploy_in_cluster(&self) -> bool {
        self.external_server.is_none() && self.enabled
    }

    /// Returns the NFS server address to use in volume mounts.
    ///
    /// For in-cluster servers, provide `stack_name` and `namespace` to derive
    /// the cluster-local DNS name. For external servers, returns the configured
    /// `external_server` address.
    pub fn server_address(&self, stack_name: &str, namespace: &str) -> Option<String> {
        if let Some(ref ext) = self.external_server {
            Some(ext.clone())
        } else if self.enabled {
            Some(format!(
                "{stack_name}-nfs-server.{namespace}.svc.cluster.local"
            ))
        } else {
            None
        }
    }

    /// Compute the NFS server-side path for a given media subpath.
    ///
    /// For in-cluster servers `/nfsshare` is the NFSv4 root (`fsid=0`), so
    /// clients mount paths relative to it: `nfs_path("/movies")` → `"/movies"`.
    ///
    /// For external servers the export root is `external_path`, so
    /// `nfs_path("/movies")` with `external_path="/volume1"` → `"/volume1/movies"`.
    pub fn nfs_path(&self, media_subpath: &str) -> String {
        if self.external_server.is_some() {
            let root = self.external_path.trim_end_matches('/');
            if root.is_empty() || root == "/" {
                media_subpath.to_string()
            } else {
                format!("{root}{media_subpath}")
            }
        } else {
            media_subpath.to_string()
        }
    }
}

fn default_nfs_storage_size() -> String {
    "1Ti".to_string()
}

fn default_movies_path() -> String {
    "/movies".to_string()
}

fn default_tv_path() -> String {
    "/tv".to_string()
}

fn default_music_path() -> String {
    "/music".to_string()
}

fn default_movies_4k_path() -> String {
    "/movies-4k".to_string()
}

fn default_tv_4k_path() -> String {
    "/tv-4k".to_string()
}

fn default_external_path() -> String {
    "/".to_string()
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
