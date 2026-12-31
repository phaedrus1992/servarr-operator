# ServarrApp CRD Field Reference

**API Group:** `servarr.dev`
**Version:** `v1alpha1`
**Kind:** `ServarrApp`
**Short Name:** `sa`
**Scope:** Namespaced

---

## Top-Level Spec Fields

| Field | Type | Required | Default |
|---|---|---|---|
| `app` | `AppType` | Yes | -- |
| `instance` | `string` | No | -- |
| `image` | `ImageSpec` | No | Per-app defaults |
| `uid` | `int64` | No | `65534` |
| `gid` | `int64` | No | `65534` |
| `security` | `SecurityProfile` | No | Per-app defaults |
| `service` | `ServiceSpec` | No | Per-app defaults |
| `serviceName` | `string` | No | -- |
| `gateway` | `GatewaySpec` | No | -- |
| `resources` | `ResourceRequirements` | No | limits: 1 cpu / 512Mi, requests: 100m / 128Mi |
| `persistence` | `PersistenceSpec` | No | Per-app defaults |
| `env` | `[]EnvVar` | No | `[{name: TZ, value: UTC}]` |
| `probes` | `ProbeSpec` | No | HTTP `/` with defaults |
| `scheduling` | `NodeScheduling` | No | -- |
| `networkPolicy` | `bool` | No | -- |
| `networkPolicyConfig` | `NetworkPolicyConfig` | No | -- |
| `appConfig` | `AppConfig` | No | -- |
| `apiKeySecret` | `string` | No | -- |
| `adminCredentials` | `AdminCredentialsSpec` | No | -- |
| `apiHealthCheck` | `ApiHealthCheckSpec` | No | -- |
| `backup` | `BackupSpec` | No | -- |
| `imagePullSecrets` | `[]string` | No | -- |
| `podAnnotations` | `map[string]string` | No | -- |
| `gpu` | `GpuSpec` | No | -- |
| `prowlarrSync` | `ProwlarrSyncSpec` | No | -- |
| `seerrSync` | `SeerrSyncSpec` | No | -- |
| `bazarrSync` | `BazarrSyncSpec` | No | -- |
| `subgenSync` | `SubgenSyncSpec` | No | -- |
| `maintainerrSync` | `MaintainerrSyncSpec` | No | -- |

The credential variables that the operator sets, such as `USER`, `PASS` and `SONARR__AUTH__APIKEY`, win over an `env` entry of the same name.

---

## Field Details

### `app`

**Type:** `AppType` (enum) -- **Required**

Selects which application this resource manages. The operator uses this to determine default images, ports, security profiles, and volume layouts.

Valid values: `Plex`, `Jellyfin`, `SshBastion`, `FileServer`, `Sabnzbd`, `Transmission`, `Sonarr`, `Radarr`, `Lidarr`, `Tautulli`, `Seerr`, `Maintainerr`, `Prowlarr`, `Jackett`, `Bazarr`, `Subgen`, `Unpackerr`, `Cleanuparr`, `Houndarr`

```yaml
spec:
  app: Sonarr
```

---

### `instance`

**Type:** `string` -- **Optional**

Label to distinguish multiple instances of the same app type within a namespace. Appended to generated resource names (e.g. `sonarr-4k`).

```yaml
spec:
  app: Sonarr
  instance: "4k"
```

---

### `image`

**Type:** `ImageSpec` -- **Optional**

Override the default container image. When omitted, the operator uses a built-in default per `app` type.

| Sub-field | Type | Default |
|---|---|---|
| `repository` | `string` | Per-app |
| `tag` | `string` | Per-app |
| `digest` | `string` | `""` |
| `pullPolicy` | `string` | `"IfNotPresent"` |

Every sub-field is optional. Any field you omit (or leave empty) inherits the
per-`app` default, so you can override just `tag` — e.g. to pin a `develop`
build — without repeating the default `repository`. If `digest` is set, it
takes precedence over `tag`.

#### Subgen on arm64

The default Subgen image has an `amd64` build only, and it can use an NVIDIA GPU.
On an `arm64` node, select the CPU image of Subgen and the node:

```yaml
apiVersion: servarr.dev/v1alpha1
kind: ServarrApp
metadata:
  name: subgen
spec:
  app: Subgen
  image:
    repository: mccloud/subgen
    tag: cpu
    pullPolicy: Always
  scheduling:
    nodeSelector:
      kubernetes.io/arch: arm64
```

The CPU image transcribes more slowly than the GPU image. Do not set `gpu` or an NVIDIA node selector with it.
The `cpu` tag moves. For a fixed image, set `image.digest` to the digest of the multi-platform manifest.
`docker buildx imagetools inspect mccloud/subgen:cpu` shows that digest and the platforms.
On a cluster with both architectures, keep the GPU image on `amd64` nodes with `kubernetes.io/arch: amd64`.

```yaml
spec:
  image:
    repository: lscr.io/linuxserver/sonarr
    tag: "4.0.2"
    pullPolicy: IfNotPresent
```

```yaml
# Pin only the tag; repository inherits the app default.
spec:
  image:
    tag: "develop"
```

---

### `uid` / `gid`

**Type:** `int64` -- **Optional** -- **Default:** `65534`

User and group IDs for the container process. Used for PUID/PGID environment variables (LinuxServer images) or `runAsUser`/`runAsGroup` (NonRoot images), and for `fsGroup` on the pod security context.

```yaml
spec:
  uid: 1000
  gid: 1000
```

---

### `security`

**Type:** `SecurityProfile` -- **Optional**

Controls the container and pod security context. The `profileType` field selects one of three presets that determine how the remaining fields are applied.

| Sub-field | Type | Default |
|---|---|---|
| `profileType` | `SecurityProfileType` | `LinuxServer` |
| `user` | `int64` | `65534` |
| `group` | `int64` | `65534` |
| `runAsNonRoot` | `bool` | Derived from `profileType` |
| `readOnlyRootFilesystem` | `bool` | `false` |
| `allowPrivilegeEscalation` | `bool` | `false` |
| `capabilitiesAdd` | `[]string` | `[]` |
| `capabilitiesDrop` | `[]string` | `["ALL"]` for LinuxServer/NonRoot |

**Profile types:**

| Type | Behavior |
|---|---|
| `LinuxServer` | For s6-overlay images. Adds CHOWN, SETGID, SETUID capabilities. Sets PUID/PGID env vars and fsGroup from `user`/`group`. |
| `NonRoot` | For images that run as non-root natively. Sets `runAsUser`/`runAsGroup`/`fsGroup` from `user`/`group`. |
| `Custom` | Full manual control over all security context fields. |

```yaml
spec:
  security:
    profileType: NonRoot
    user: 1000
    group: 1000
    readOnlyRootFilesystem: true
    capabilitiesDrop:
      - ALL
```

---

### `service`

**Type:** `ServiceSpec` -- **Optional**

Configures the Kubernetes Service created for the app. When omitted, the operator creates a ClusterIP service on the app's default port.

| Sub-field | Type | Default |
|---|---|---|
| `serviceType` | `string` | `"ClusterIP"` |
| `ports` | `[]ServicePort` | Per-app defaults |

Give at least one port, or omit `service`. Each URL to the app uses the first port.

**ServicePort fields:**

| Field | Type | Default |
|---|---|---|
| `name` | `string` | -- |
| `port` | `int32` | -- |
| `protocol` | `string` | `"TCP"` |
| `containerPort` | `int32` | Same as `port` if omitted |
| `hostPort` | `int32` | -- |

```yaml
spec:
  service:
    serviceType: ClusterIP
    ports:
      - name: http
        port: 8989
      - name: metrics
        port: 9090
        protocol: TCP
```

---

### `serviceName`

**Type:** `string` -- **Optional**

Overrides the name of the generated Service (and the `backendRef` used by any
Gateway route). By default the Service is named after the resource; set this to
preserve a stable DNS name when renaming a ServarrApp or matching an existing
in-cluster hostname.

```yaml
spec:
  serviceName: sonarr
```

---

### `gateway`

**Type:** `GatewaySpec` -- **Optional**

Configures Gateway API routing (HTTPRoute or TCPRoute) for external access.

| Sub-field | Type | Default |
|---|---|---|
| `enabled` | `bool` | `false` |
| `routeType` | `RouteType` | `Http` |
| `parentRefs` | `[]GatewayParentRef` | `[]` |
| `hosts` | `[]string` | `[]` |
| `tls` | `TlsSpec` | -- |

**TlsSpec fields:**

| Field | Type | Default |
|---|---|---|
| `enabled` | `bool` | `false` |
| `certIssuer` | `string` | `""` |
| `secretName` | `string` | Derived from app name |

When `tls.enabled` is true, the operator creates a cert-manager Certificate resource and switches the route type to TCPRoute for TLS pass-through.

**GatewayParentRef fields:**

| Field | Type | Default |
|---|---|---|
| `name` | `string` | -- |
| `namespace` | `string` | `""` |
| `sectionName` | `string` | `""` |

```yaml
spec:
  gateway:
    enabled: true
    routeType: Http
    parentRefs:
      - name: main-gateway
        namespace: gateway-system
    hosts:
      - sonarr.example.com
    tls:
      enabled: true
      certIssuer: letsencrypt-prod
```

---

### `resources`

**Type:** `ResourceRequirements` -- **Optional**

CPU and memory resource limits and requests for the container.
Set only the values that you want to change.
An empty or absent value takes the next layer: `split4kOverrides`, then the app, then the `MediaStack` defaults, then the built-in default of the app.
The webhook rejects a request that is above its limit after this merge.
For example, `limits.cpu: 50m` alone is rejected, because the default request is `100m`.

| Sub-field | Type | Default |
|---|---|---|
| `limits.cpu` | `string` | `"1"` |
| `limits.memory` | `string` | `"512Mi"` |
| `requests.cpu` | `string` | `"100m"` |
| `requests.memory` | `string` | `"128Mi"` |

```yaml
spec:
  resources:
    limits:
      cpu: "2"
      memory: 1Gi
    requests:
      cpu: 250m
      memory: 256Mi
```

---

### `persistence`

**Type:** `PersistenceSpec` -- **Optional**

Configures persistent storage. Supports PVC-backed volumes and NFS mounts.

| Sub-field | Type | Default |
|---|---|---|
| `volumes` | `[]PvcVolume` | Per-app defaults |
| `nfsMounts` | `[]NfsMount` | `[]` |
| `removedDefaultVolumes` | `[]string` | `[]` |

**PvcVolume fields:**

| Field | Type | Default |
|---|---|---|
| `name` | `string` | -- |
| `mountPath` | `string` | -- |
| `accessMode` | `string` | `"ReadWriteOnce"` |
| `size` | `string` | `"1Gi"` |
| `storageClass` | `string` | `""` (cluster default) |
| `existingClaimName` | `string` | -- |
| `allowClusterDefault` | `bool` | `false` |

When `existingClaimName` is set, the operator mounts that pre-existing PVC
instead of creating a new one (it does not own or delete the claim).

The `/config` volume of Cleanuparr, Houndarr and Unpackerr is a protected config volume: each
app keeps an embedded SQLite database there, and an NFS-backed claim breaks its locking. For
those volumes the operator will not create a claim from the cluster default. It uses the
operator's `defaultConfigStorageClass`, or an explicit `storageClass`, or the volume's
`allowClusterDefault: true`. If none of those applies, no claim is created and the ServarrApp
reports `ConfigStorageReady=False` with reason `StorageClassRequired`. See
[installation](installation.md#defaultconfigstorageclass).

### Migrating a protected config claim off NFS

A claim's StorageClass is immutable, so the migration makes a new claim and points the app at
it through `existingClaimName`. The old claim is never deleted by the operator.

```bash
# 1. Stop the app, so SQLite is not copied mid-write. The operator restores the replica
#    count on its next reconcile, so run steps 2 and 3 before that happens.
kubectl -n media scale deploy/media-cleanuparr --replicas=0

# 2. Create a new claim on the safe class the operator default uses (or any class you name).
kubectl -n media apply -f - <<'EOF'
apiVersion: v1
kind: PersistentVolumeClaim
metadata:
  name: media-cleanuparr-config-local
spec:
  accessModes: [ReadWriteOnce]
  storageClassName: openebs-hostpath
  resources:
    requests:
      storage: 1Gi
EOF

# 3. Copy /config from the old claim to the new one with a one-off pod.
kubectl -n media apply -f - <<'EOF'
apiVersion: v1
kind: Pod
metadata:
  name: cleanuparr-config-copy
spec:
  restartPolicy: Never
  containers:
    - name: copy
      image: busybox
      command: ["sh", "-c", "cp -a /old/. /new/"]
      volumeMounts:
        - {name: old, mountPath: /old}
        - {name: new, mountPath: /new}
  volumes:
    - name: old
      persistentVolumeClaim: {claimName: media-cleanuparr-config}
    - name: new
      persistentVolumeClaim: {claimName: media-cleanuparr-config-local}
EOF
kubectl -n media wait --for=condition=Succeeded pod/cleanuparr-config-copy --timeout=10m
kubectl -n media logs cleanuparr-config-copy
kubectl -n media delete pod cleanuparr-config-copy

# 4. Point the ServarrApp at the new claim, then scale back up. The operator restores any
#    compiled default volume this patch omits, so only the config volume changes.
kubectl -n media patch servarrapp media-cleanuparr --type merge -p \
  '{"spec":{"persistence":{"volumes":[{"name":"config","mountPath":"/config","size":"1Gi","existingClaimName":"media-cleanuparr-config-local"}]}}}'
kubectl -n media scale deploy/media-cleanuparr --replicas=1

# 5. Verify the app started and its database is healthy, then retire the old claim yourself.
```

Do not copy a live SQLite database and its WAL file separately: that is not a backup. Stop the
app first, or use the app's own online backup.

While the claim sits on the wrong class, the ServarrApp reports `ConfigStorageReady=False` with reason `StorageClassMigrationRequired`, in addition to the `ConfigStorageMigrationAdvisory` Warning Event.

**NfsMount fields:**

| Field | Type | Default |
|---|---|---|
| `name` | `string` | -- |
| `server` | `string` | -- |
| `path` | `string` | -- |
| `mountPath` | `string` | -- |
| `readOnly` | `bool` | `false` |

**`removedDefaultVolumes`:** names of compiled default volumes (e.g. `downloads`, `config`)
this app-type would normally get automatically that the override intentionally removes, rather
than replaces. Without naming a volume here, the operator always restores any app-type default
volume a `volumes` override drops -- there is no other way to opt out of a default volume. Listing
the same name in `volumes` still wins over a tombstone here.

**Collision rules:** a `volumes`/`nfsMounts` entry is rejected (at `kubectl apply` time, or on
the next reconcile if the admission webhook is disabled) when:

- its `mountPath` matches another entry's, an operator-reserved mount (e.g. Transmission's
  `/watch`, or `/run/secrets/admin` when `adminCredentials` is set), or a reserved mount spelled
  through a known base-image symlink alias (e.g. `/var/run/...` for a mount reserved at
  `/run/...`)
- its `mountPath` contains a literal `.` or `..` segment, even one that doesn't collide with anything
- its `mountPath` contains an empty segment, such as `/config//x` (the admission webhook only)
- its `name` matches another entry's, or an operator-reserved volume name -- an NFS mount's name
  collides under the `nfs-<name>` prefix it actually gets in the pod spec, so e.g. `nfs-data` and
  an NFS mount named `data` collide even though the `PersistenceSpec` names differ

```yaml
spec:
  persistence:
    volumes:
      - name: config
        mountPath: /config
        size: 5Gi
        storageClass: longhorn
    nfsMounts:
      - name: media
        server: nas.local
        path: /volume1/media
        mountPath: /media
        readOnly: false
      # Replace the app-type's default `downloads` PVC with this NFS mount at
      # the same path -- requires removedDefaultVolumes below, otherwise the
      # operator restores the dropped `downloads` PVC and the reconcile fails
      # on the mount_path collision.
      - name: downloads-nfs
        server: nas.local
        path: /volume1/downloads
        mountPath: /downloads
        readOnly: false
    removedDefaultVolumes:
      - downloads
```

---

### `env`

**Type:** `[]EnvVar` -- **Optional** -- **Default:** `[{name: TZ, value: UTC}]`

Extra environment variables injected into the container. Each entry has `name` and `value` fields.

```yaml
spec:
  env:
    - name: TZ
      value: America/New_York
    - name: DOCKER_MODS
      value: ghcr.io/gilbn/theme.park:sonarr
```

---

### `probes`

**Type:** `ProbeSpec` -- **Optional**

Liveness and readiness probe configuration for the container.

| Sub-field | Type | Default |
|---|---|---|
| `liveness` | `ProbeConfig` | Set by app. See the note below. |
| `readiness` | `ProbeConfig` | Set by app. See the note below. |

Most apps use HTTP probes, and Transmission and SSH bastion use TCP probes.
A Transmission app with credentials gets an `Exec` probe that runs `curl` in the pod.

**ProbeConfig fields:**

| Field | Type | Default |
|---|---|---|
| `probeType` | `ProbeType` | The app default |
| `path` | `string` | `"/"` |
| `command` | `[]string` | `[]` (Exec probes only) |
| `initialDelaySeconds` | `int32` | `30` |
| `periodSeconds` | `int32` | `10` |
| `timeoutSeconds` | `int32` | `5` |
| `failureThreshold` | `int32` | `5` |

Valid `probeType` values: `Http`, `Tcp`, `Exec`

```yaml
spec:
  probes:
    liveness:
      probeType: Http
      path: /ping
      initialDelaySeconds: 60
      periodSeconds: 15
    readiness:
      probeType: Tcp
      initialDelaySeconds: 10
```

---

### `scheduling`

**Type:** `NodeScheduling` -- **Optional**

Controls pod placement via node selectors, tolerations, and affinity rules.

| Sub-field | Type | Default |
|---|---|---|
| `nodeSelector` | `map[string]string` | `{}` |
| `tolerations` | `[]object` | `[]` |
| `affinity` | `object` | -- |

Tolerations and affinity accept raw Kubernetes JSON objects matching the upstream API.

```yaml
spec:
  scheduling:
    nodeSelector:
      kubernetes.io/arch: amd64
    tolerations:
      - key: gpu
        operator: Equal
        value: "true"
        effect: NoSchedule
```

---

### `networkPolicy`

**Type:** `bool` -- **Optional**

Simple toggle to create a NetworkPolicy for the app. When `true`, the operator generates a policy with both Ingress and Egress rules: ingress on the app's service ports from the same namespace and from the operator pod, plus egress for same-namespace pod-to-pod traffic and DNS resolution.

For fine-grained control, use `networkPolicyConfig` instead (it takes precedence over this field).

When an app turns its NetworkPolicy off, the operator deletes the policy that it made.

```yaml
spec:
  networkPolicy: true
```

---

### `networkPolicyConfig`

**Type:** `NetworkPolicyConfig` -- **Optional**

Fine-grained NetworkPolicy configuration. When set, takes precedence over the boolean `networkPolicy` field.

| Sub-field | Type | Default |
|---|---|---|
| `allowSameNamespace` | `bool` | `true` |
| `allowDns` | `bool` | `true` |
| `allowInternetEgress` | `bool` | `false` |
| `deniedCidrBlocks` | `[]string` | `[]` |
| `customEgressRules` | `[]object` | `[]` |

`customEgressRules` accepts raw Kubernetes `NetworkPolicyEgressRule` JSON objects.

```yaml
spec:
  networkPolicyConfig:
    allowSameNamespace: true
    allowDns: true
    allowInternetEgress: false
    deniedCidrBlocks:
      - 10.0.0.0/8
      - 172.16.0.0/12
      - 192.168.0.0/16
```

---

### `appConfig`

**Type:** `AppConfig` (enum) -- **Optional**

App-specific configuration. This is a tagged enum -- use the variant name matching your app type as the key.

#### Variant: `Transmission`

| Sub-field | Type | Default |
|---|---|---|
| `settings` | `object` | `{}` |
| `peerPort` | `PeerPortConfig` | -- |
| `auth` | `TransmissionAuth` | -- |

The operator writes its default settings, and the keys in `settings` replace the defaults with the same name.
A key that is in neither stays as Transmission last wrote it.

The LinuxServer image writes some of these keys again at each pod start, such as `rpc-whitelist-enabled` and `rpc-host-whitelist-enabled`.
After that, the operator applies your `settings` one more time, so your values have effect.
A `rpc-whitelist` of yours must also hold the addresses of the operator and of the apps that call Transmission.
The operator adds the loopback addresses `127.0.0.1` and `::1` for the health probe.
With `rpc-host-whitelist-enabled`, the list must hold the Service name.
The image turns the IP whitelist on only when the `WHITELIST` environment variable is set.
When the app has no `adminCredentials` and no `appConfig.transmission.auth`, the operator sets `WHITELIST` to `127.0.0.1,::1,10.*,172.*,192.168.*`.
Transmission then refuses a client from another address range, such as `100.64.0.0/10` or an IPv6 pod network.
Set `WHITELIST` in `env` to use another list.
When the app has credentials, the whitelist is off unless `env` sets `WHITELIST`, and the credentials control access.
The default list admits every pod of a `10.*`, `172.*`, or `192.168.*` network.
Set `adminCredentials`, or restrict access with `networkPolicyConfig`.

When `adminCredentials` is set, the operator sends one request without credentials at each reconcile.
The `RpcAuthEnforced` condition is `False` when Transmission accepts that request.

The operator also reads the settings in use with `session-get` at each reconcile, when `apiHealthCheck` is on.
The `TransmissionSettingsApplied` condition is `False` when a key of `settings` has another value in the daemon.
The condition names the keys, and not their values.
A `SettingsNotApplied` Warning Event is published.
A key that the daemon does not report cannot be checked, such as `rpc-password`. The message of a `True` condition names these keys.
The condition is `Unknown` when the operator cannot read the settings from the daemon.

**PeerPortConfig fields:**

| Field | Type | Default |
|---|---|---|
| `port` | `int32` | -- |
| `hostPort` | `bool` | `false` |
| `randomOnStart` | `bool` | `false` |
| `randomLow` | `int32` | `49152` |
| `randomHigh` | `int32` | `65535` |

`randomOnStart` makes Transmission pick a new port at each start.
The daemon then ignores the `port` value.
The Service, the NetworkPolicy, and the host port keep the fixed `port` value.
Peers cannot reach the daemon through them when `randomOnStart` is `true`.
Set `randomOnStart` to `false` when other peers must connect to this app.

**TransmissionAuth fields:**

| Field | Type |
|---|---|
| `secretName` | `string` |

```yaml
spec:
  appConfig:
    transmission:
      settings:
        download-dir: /downloads/complete
        incomplete-dir: /downloads/incomplete
      peerPort:
        port: 51413
        hostPort: true
      auth:
        secretName: transmission-credentials
```

#### Variant: `Sabnzbd`

| Sub-field | Type | Default |
|---|---|---|
| `hostWhitelist` | `[]string` | `[]` |
| `tarUnpack` | `bool` | `false` |

`hostWhitelist` lists hostnames SABnzbd should accept connections from (required for reverse proxy setups). The operator also adds the names of the Service. A name that you add in SABnzbd stays, and a name that you remove from `hostWhitelist` is removed at the next pod start, unless `sabnzbd.ini` already held it before the operator added it. The pod writes `sabnzbd.ini` as the app user, so that user must be able to write `/config`. On NFS or `hostPath`, give the directory to the `uid` and `gid` of the app. `tarUnpack` installs compression tools and adds a post-processing script for automatic archive unpacking.

```yaml
spec:
  appConfig:
    sabnzbd:
      hostWhitelist:
        - sabnzbd.example.com
      tarUnpack: true
```

#### Variant: `Prowlarr`

| Sub-field | Type | Default |
|---|---|---|
| `customDefinitions` | `[]IndexerDefinition` | `[]` |

Each definition creates a YAML file at `/config/Definitions/Custom/{name}.yml` inside the Prowlarr container.

**IndexerDefinition fields:**

| Field | Type |
|---|---|
| `name` | `string` |
| `content` | `string` |

```yaml
spec:
  appConfig:
    prowlarr:
      customDefinitions:
        - name: my-private-tracker
          content: |
            id: my-private-tracker
            name: My Private Tracker
            ...
```

#### Variant: `Seerr`

| Sub-field | Type | Default |
|---|---|---|
| `sonarr` | `SeerrServerDefaults` | -- |
| `radarr` | `SeerrServerDefaults` | -- |

**SeerrServerDefaults fields:**

| Field | Type | Default |
|---|---|---|
| `profileId` | `float64` | -- |
| `profileName` | `string` | -- |
| `rootFolder` | `string` | -- |
| `minimumAvailability` | `string` | -- (Radarr only) |
| `enableSeasonFolders` | `bool` | -- (Sonarr only) |
| `fourK` | `SeerrServerDefaults4k` | -- |

The `fourK` sub-object has the same fields as `SeerrServerDefaults` and is used for 4K instances.

```yaml
spec:
  appConfig:
    seerr:
      sonarr:
        profileId: 1
        profileName: "HD-1080p"
        rootFolder: "/tv"
        enableSeasonFolders: true
        fourK:
          profileId: 5
          profileName: "Ultra-HD"
          rootFolder: "/tv4k"
          enableSeasonFolders: true
      radarr:
        profileId: 1
        profileName: "HD-1080p"
        rootFolder: "/movies"
        minimumAvailability: "released"
        fourK:
          profileId: 5
          profileName: "Ultra-HD"
          rootFolder: "/movies4k"
          minimumAvailability: "released"
```

#### Variant: `SshBastion`

The SSH bastion is a jump host.
Its users get a shell, with TCP forwarding on, and it mounts no media.
For file access, use a [`FileServer`](#variant-fileserver).

| Sub-field | Type | Default |
|---|---|---|
| `users` | `[]SshUser` | `[]` |
| `enablePasswordAuth` | `bool` | `false` |
| `gatewayPorts` | `bool` | `false` |
| `motd` | `string` | `""` |

**SshUser fields:**

| Field | Type | Default |
|---|---|---|
| `name` | `string` | -- |
| `uid` | `int64` | -- |
| `gid` | `int64` | -- |
| `mode` | `SshMode` | `shell` |
| `shell` | `string` | `/bin/sh` |
| `publicKeys` | `string` | `""` (one key per line) |

`shell` is the only accepted `mode`.
A stored user with another mode gets no account, and the `SshUsersSkipped` condition names the user.
See [Upgrading to 2.0](upgrade-2.0.md).

The operator keeps the public keys in the Secret `<name>-authorized-keys`.
When you remove a user, the operator removes their key from that Secret, for a `SshBastion` and a `FileServer`.
The operator does not change a Secret of that name that a person made or that another object owns.
When a user that gets an account has a public key, the reconcile stops at that Secret.
The app is then not `Ready`, and the status condition `SecretsOwned` is `False` and names the Secret.
The same condition names a `<name>-rpc-password` Secret that the app does not own.

```yaml
spec:
  app: SshBastion
  appConfig:
    sshBastion:
      users:
        - name: admin
          uid: 1000
          gid: 1000
          publicKeys: |
            ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA... admin@example.com
```

#### Variant: `FileServer`

A read-only file server with `rsync` on port 2222 and SFTP on port 2223.
The library is the `persistence` volumes and NFS mounts of the resource, except `host-keys`.

| Sub-field | Type | Default |
|---|---|---|
| `users` | `[]FileUser` | `[]` |
| `sftpParentRefs` | `[]GatewayParentRef` | `[]` (no SFTP route) |

**FileUser fields:**

| Field | Type | Default |
|---|---|---|
| `name` | `string` | -- |
| `uid` | `int64` | -- (1000 or above, not 65534, one for each user) |
| `gid` | `int64` | -- (above 0, users can share it) |
| `publicKeys` | `string` | `""` (one key per line) |
| `folders` | `[]string` | `[]` (the user sees nothing) |
| `allFolders` | `bool` | `false` |

A folder is the name of a volume or NFS mount, with an optional path below it, such as `tv/Taskmaster`.
`folders` and `allFolders` cannot both be set.
One folder of a user cannot hold another folder of that user.

Each listed folder is mounted read-only for that user.
A user cannot open a shell or forward a port, and the pod can open no connection.
A folder path that does not exist on the volume is created there, empty, so check the spelling.
When the volume refuses that write, such as a read-only NFS export, the pod does not start.
The status condition `FileUsersSkipped` names each user or folder that got nothing.
`networkPolicy: false` removes the limit on the connections of the pod.
The `NetworkPolicy` has an effect only when the network plugin enforces it.


#### Variant: `Unpackerr`

Unpackerr has no live API, so the operator seeds `/config/unpackerr.conf` once, at pod
creation, from this config -- it does not update on later reconciles. One optional
instance per *arr kind.

| Sub-field | Type |
|---|---|
| `sonarr` | `UnpackerrArrInstance` |
| `radarr` | `UnpackerrArrInstance` |
| `lidarr` | `UnpackerrArrInstance` |
| `readarr` | `UnpackerrArrInstance` |

**UnpackerrArrInstance fields:**

| Field | Type | Description |
|---|---|---|
| `url` | `string` | Base URL of the *arr instance, e.g. `http://sonarr.media.svc:8989` |
| `apiKeySecret` | `string` | Secret containing the instance's API key (key: `api-key`) |

```yaml
spec:
  app: Unpackerr
  appConfig:
    unpackerr:
      sonarr:
        url: http://sonarr.media.svc:8989
        apiKeySecret: sonarr-api-key
      radarr:
        url: http://radarr.media.svc:7878
        apiKeySecret: radarr-api-key
```

#### Variant: `Cleanuparr`

The operator sets the feature settings of Cleanuparr from this config.
When `appConfig.cleanuparr` is absent, the operator writes no Cleanuparr setting.
An object that is present turns on all four features, and a field that you set to `false` always wins.
Write `cleanuparr: {}` to get the defaults.

| Sub-field | Type | Default |
|---|---|---|
| `queueCleanerEnabled` | `bool` | `true` |
| `downloadCleanerEnabled` | `bool` | `true` |
| `orphanedFilesEnabled` | `bool` | `true` |
| `contentBlockerEnabled` | `bool` | `true` |
| `blocklistUrl` | `string` | The strict Cleanuparr list |
| `orphanedFiles` | `[]CleanuparrOrphanedFiles` | `[]` |
| `queueCleaner` | `CleanuparrQueueCleaner` | Failed-import and metadata strikes, one stall rule, one slow rule |
| `downloadCleaner` | `CleanuparrDownloadCleaner` | No rules |
| `arrFailedImportMaxStrikes` | `CleanuparrArrStrikes` | Unset. Cleanuparr keeps its own value |

`blocklistUrl` accepts only two values:

- `https://raw.githubusercontent.com/Cleanuparr/Cleanuparr/refs/heads/main/blacklist` (strict, the default).
- `https://raw.githubusercontent.com/Cleanuparr/Cleanuparr/refs/heads/main/blacklist_permissive`.

The admission webhook rejects any other value.
Cleanuparr fetches this URL from inside the cluster, so a free value would give a tenant a server-side request.
The upstream lists change over time. They are not a fixed safety guarantee.
The operator sets the list for Sonarr and Radarr, and does not change Lidarr.

**CleanuparrOrphanedFiles fields:**

| Field | Type | Default | Description |
|---|---|---|---|
| `transmissionRef` | `string` | -- | Name of a Transmission app in the namespace of Cleanuparr |
| `scanDirectories` | `[]string` | -- | Absolute directories to scan. Each must be under a downloads mount of Cleanuparr |
| `orphanedDirectory` | `string` | -- | Absolute quarantine directory. It must not equal, hold, or sit inside a scan directory |
| `excludePatterns` | `[]string` | `[]` | Glob patterns that the scan skips |
| `minFileAgeHours` | `uint32` | `24` | A younger file is not an orphan |
| `purgeAfterHours` | `uint32` | unset | Delete quarantined files after this time. Unset keeps them |

Cleanuparr keeps the orphaned-files scan for each download client.
The operator finds the client from `transmissionRef`, with the ids that `cleanuparrSync.downloadClients` saved, or with the name of the client.
There is no safe path for all installs, so the operator never guesses one.
When no path is set in the spec or in Cleanuparr, `CleanuparrConfigReady` is `False` with the reason `ConfigurationRequired`, and the scan stays off.
A scan that is on does not delete files at once, because `purgeAfterHours` is unset by default.

**Cleanup rules:**

Cleanuparr removes a download after a number of strikes.
Cleanuparr counts one strike for each run of the queue cleaner job.
At the default schedule of 5 minutes, 12 strikes take about 1 hour and 24 strikes take about 2 hours.
Cleanuparr accepts 0 (off) or at least 3 strikes for a rule.
The queue cleaner rules work only while `queueCleanerEnabled` is `true`.
The download cleaner rules work only while `downloadCleanerEnabled` is `true`.

| Field | Default |
|---|---|
| `queueCleaner.failedImport.maxStrikes` | `12` |
| `queueCleaner.failedImport.patternMode`, `patterns` | `Exclude`, `[]` |
| `queueCleaner.failedImport.ignorePrivate`, `deletePrivate` | `true`, `false` |
| `queueCleaner.failedImport.skipIfNotFoundInClient` | `true` |
| `queueCleaner.downloadingMetadataMaxStrikes` | `12` |
| `queueCleaner.stallRules` | One rule: `operator-stall`, 24 strikes |
| `queueCleaner.slowRules` | One rule: `operator-slow`, 24 strikes, `maxTimeHours: 72` |
| `downloadCleaner.seedingRules[]` | None. Each rule needs `transmissionRef`, `name`, and `categories` |
| `downloadCleaner.seedingRules[].maxRatio`, `maxSeedTimeHours` | `2.0`, `168` |
| `downloadCleaner.seedingRules[].deleteSourceFiles` | `true` |
| `downloadCleaner.deadTorrents[]` | None. Each entry needs `transmissionRef` and `categories` |
| `downloadCleaner.deadTorrents[].targetCategory`, `maxStrikes` | `cleanuparr-dead`, `24` |
| `downloadCleaner.unlinked[]` | None. Each entry needs `transmissionRef` and `categories` |
| `downloadCleaner.unlinked[].targetCategory` | `cleanuparr-unlinked` |
| `arrFailedImportMaxStrikes.sonarr`, `radarr`, `lidarr` | Unset. Use `-1`, `0`, or at least `3` |

A stall rule or a slow rule has `name`, `maxStrikes`, `privacyType`, `minCompletionPercentage`, `maxCompletionPercentage`, and `resetStrikesOnProgress`.
A slow rule also has `minSpeed`, `maxTimeHours`, and `ignoreAboveSize`.
A slow rule needs `minSpeed` or `maxTimeHours`.
Set `stallRules: []` or `slowRules: []` to make no rule of that kind.

An empty object removes each failed import of a public torrent after about 1 hour.
In the default mode `Exclude`, a pattern protects a download from removal.
`deleteSourceFiles` is `true` by default, so a seeding rule that you copy removes the files of a torrent. Set it to `false` to keep them.
The operator creates a rule that is missing and updates a rule that differs.
The operator changes only the fields that this spec names, and keeps the other fields of the rule.
The operator records the id of each rule that it makes, in the ConfigMap `<app>-rule-ids`.
When a rule that it made leaves the spec, the operator turns the rule off and does not delete it.
If a `transmissionRef` does not name one saved client, the operator keeps each seeding rule with a name from that ref. It also keeps the dead-torrent or unlinked settings until each ref of that list resolves.
When two saved clients have the name of one cleaner ref, no cleaner ref counts as resolved.
A second copy of the record is in `status.cleanuparrRuleRecord`. If you delete the ConfigMap, the operator makes it again from that copy.
A turned-off seeding rule has the category `servarr-operator-disabled` and `deleteSourceFiles: false`, because Cleanuparr has no `enabled` field for it.
A rule in the spec with the name of a rule that you made is not changed. The condition reason is then `ConfigurationRequired`.
The name match ignores case. A rule name has no space at its start or end.
The dead-torrent and unlinked settings have no name, so a spec entry for a client takes them over.
A seeding rule, a dead-torrent entry, or an unlinked entry that names a Transmission app that Cleanuparr does not know gives `ConfigurationRequired`.
The operator creates and updates the rules after the prerequisites pass and before it turns a feature on. A turn-off of a removed rule runs before the prerequisite checks.

The operator reads each section, changes only the fields that it owns, and writes it back.
It keeps every other field, such as retention, exclusions, and seeding rules.
It writes the blocklist first and the enable flags last, then reads the sections again.
Cleanuparr has no revision check, so a change that you make in the UI in the same moment can be lost.
The sections are managed by the operator.

The operator writes no enable flag until all of these are true:

1. Cleanuparr accepts the API key (see [Cleanuparr first-run setup](#cleanuparr-first-run-setup)).
2. An *arr app is registered in Cleanuparr, for the queue cleaner and the content blocker.
3. Cleanuparr has an enabled download client.
4. No other cleanup is active in the namespace: the CronJob `download-cleanup` is suspended or absent, and no Transmission app sets `apiHealthCheck.autoRemoveOrphanedTorrents`.

A flag that you set to `false` is written even when one of these is not true.
The operator needs `get` and `list` on `cronjobs` for the check, so upgrade the chart with the operator.

The `CleanuparrConfigReady` condition reports the result.
When it is `True`, the message gives the configured and the effective state of each feature.
When it is `False`, the reason is one of these:

| Reason | Meaning |
|---|---|
| `WaitingForBootstrap` | The Cleanuparr API key does not work yet. |
| `InvalidConfiguration` | The config breaks a rule of the webhook. |
| `PrerequisiteMissing` | No *arr app or no download client is available. |
| `CompetingCleanupOwner` | Another cleanup is active. The message names it. |
| `ConflictCheckFailed` | The operator cannot read the CronJobs or the apps. |
| `ConfigurationRequired` | A scan directory is missing, or a client that a scan or a rule names is not found. |
| `ReadFailed` | Cleanuparr gives no valid answer. |
| `ApplyFailed` | A write failed. The message names the sections that were written and the sections that failed. |
| `ReadbackMismatch` | Cleanuparr does not hold the settings or the rules after the write. The message names the rules. |

The operator does not roll back after a partial failure.
A later reconcile writes only what is still different.

```yaml
spec:
  app: Cleanuparr
  appConfig:
    cleanuparr:
      contentBlockerEnabled: true
      orphanedFiles:
        - transmissionRef: transmission
          scanDirectories: [/downloads/complete]
          orphanedDirectory: /downloads/.orphaned
```

---

### `apiKeySecret`

**Type:** `string` -- **Optional**

Name of a Kubernetes Secret in the same namespace containing an `api-key` data field. The operator reads the API key from this Secret for API health checks and backup operations.

```yaml
spec:
  apiKeySecret: sonarr-api-key
```

The referenced Secret should look like:

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: sonarr-api-key
type: Opaque
stringData:
  api-key: "your-api-key-here"
```

---

### `adminCredentials`

**Type:** `AdminCredentialsSpec` -- **Optional**

References a Secret holding the desired admin `username` and `password`. The
operator applies them declaratively and re-applies on Secret rotation. Some apps take no account. See
[Admin Credentials](admin-credentials.md) for the full per-app mechanism.

| Sub-field | Type | Default |
|---|---|---|
| `secretName` | `string` | -- |

```yaml
spec:
  adminCredentials:
    secretName: media-admin
```

#### Cleanuparr first-run setup

A `Cleanuparr` app with `adminCredentials` and `apiKeySecret` gets its account and its API key from the operator.
The operator never edits the `adminCredentials` Secret.
The `username` must have 3 to 50 characters, and the `password` must have 8 to 128 characters.

The operator takes these steps on each reconcile:

1. It reads the `api-key` of the `apiKeySecret` Secret. A key that Cleanuparr accepts ends the process.
2. It reads the setup state of Cleanuparr. When no account exists, it makes one and closes the setup.
3. It logs in with the credentials and reads the API key of the account.
4. It writes the key to the `apiKeySecret` Secret, with the app as owner. The operator does not make a random key for Cleanuparr.
5. It calls the Cleanuparr API with the new key. The `BootstrapReady` condition becomes `True` after this call works.

A `Secret` that you made yourself is read only.
When its key is wrong, `BootstrapReady` is `False` with the reason `ApiKeyMismatch`.
Fix the key, or delete the Secret.
A `Secret` that the operator made is changed to the key that Cleanuparr gives.

Sync and settings writes wait until `BootstrapReady` is `True`.
The Gateway route of the app is not made until `BootstrapReady` is `True`.
An existing route stays in place.
The first-run setup routes of Cleanuparr need no login.
The operator sets a NetworkPolicy that limits these routes to the operator pods until the first login works (#973).
The `AdminAccountVerified` condition records that login, and a later `BootstrapReady` failure does not restrict the app again.
The `AdminAccountCreated` condition records that the operator made the account and has not seen its setup closed.
It names no account, so remove the status condition if you reset the Cleanuparr data while it is present.
If you delete the data volume of the app, the restriction does not return.
The NetworkPolicy uses the `OPERATOR_NAMESPACE` env var, set via the downward API in the Helm chart, to identify the operator namespace.
When `OPERATOR_NAMESPACE` is not set, the restriction does not apply, so run a fresh install only in a network that you trust.
The restriction also does not apply with `networkPolicy: false` and no `networkPolicyConfig`.
In both cases, the operator publishes a `FirstRunRoutesOpen` Warning Event until it verifies a login.
When a NetworkPolicy of another owner has the name of the app, the Event is `FirstRunRoutesUnknown`.
When the operator cannot check or delete the old policy, the `StaleNetworkPolicyNotDeleted` Event names the risk.

The reasons of `BootstrapReady` when it is `False`:

| Reason | Meaning |
|---|---|
| `BootstrapInProgress` | The operator is making the account. |
| `ApiKeySecretMissing` | `apiKeySecret` is not set. |
| `ApiKeyMismatch` | A Secret that the operator does not own holds a rejected key. |
| `AdminCredentialsSecretMissing` | The Secret of `adminCredentials` is not found. |
| `AdminCredentialsSecretUnreadable` | The API server did not give the Secret. The operator tries again soon. |
| `AdminCredentialsIncomplete` | The Secret has no usable `username` or `password`. |
| `BootstrapCredentialsInvalid` | The user name or password is outside the Cleanuparr limits. |
| `BootstrapCredentialsRejected` | Cleanuparr rejects the credentials of an existing account. |
| `BootstrapMfaRequired` | The account has a second factor. |
| `BootstrapOidcOnly` | Cleanuparr accepts OIDC login only. |
| `BootstrapRateLimited` | Cleanuparr limits the request rate. The message names the time of the next attempt, at most one hour ahead. A changed `adminCredentials` Secret does not shorten the wait; a restart of the operator ends it. |
| `BootstrapCreateRateLimited` | Cleanuparr limits the request that makes the account. The message names the time of the next attempt. |
| `BootstrapRecoveryRequired` | An account with open setup exists that the operator did not make. Finish the setup in the UI. |
| `BootstrapCompleteFailed` | The account exists but the setup is open. |
| `ApiKeySecretWriteFailed` | The operator cannot write the Secret. The account is not changed. |
| `ApiKeySecretConflict` | Another writer changed the Secret. The operator tries again. |
| `CleanuparrUnreachable` | Cleanuparr gives no answer. |
| `CleanuparrUnexpectedResponse` | Cleanuparr gives an answer that the operator cannot use. |
| `ServiceUnavailable` | The operator cannot build the Cleanuparr Service URL. |
| `ApiKeySecretUnreadable` | The operator cannot read the Secret of `apiKeySecret`. |
| `BootstrapStatusWriteFailed` | The operator cannot record the bootstrap step in the status. |
| `BootstrapCreateRejected` | Cleanuparr refused to make the account. Check the `adminCredentials` values. |
| `BootstrapKeyUnavailable` | The operator logged in but cannot read the API key. |
| `BootstrapVerifyFailed` | Cleanuparr rejects the key that it just returned. |

---

### `apiHealthCheck`

**Type:** `ApiHealthCheckSpec` -- **Optional**

Enables API-level health checking that hits the application's API endpoint (rather than just an HTTP probe). Authentication depends on the app type: Servarr-family apps and SABnzbd require `apiKeySecret` (the probe authenticates with the API key); Transmission uses `adminCredentials` if configured -- no `apiKeySecret` needed; Jellyfin and Plex are probed anonymously. When an app needs an API key but none is set, the probe is skipped with a warning rather than failing the app.

| Sub-field | Type | Default |
|---|---|---|
| `enabled` | `bool` | `false` |
| `intervalSeconds` | `uint32` | `60` (when omitted) |
| `autoRemoveOrphanedTorrents` | `bool` | `false` |

`intervalSeconds` limits how often a healthy app is re-polled: once a health condition is `True`, further probes are skipped until the interval elapses. Error, `Unknown`, and `False` conditions are re-polled immediately (not throttled), so a failure surfaces right away instead of waiting out the window. Set `intervalSeconds` to `0` to probe on every reconcile.

**Scope: `intervalSeconds` does not bound the Transmission credential check.** For a `Transmission` app with `adminCredentials`, the operator checks on every reconcile that the daemon asks for the credentials and accepts them. The pod writes the credentials at start. The operator cannot turn authentication on through RPC, because Transmission ignores those keys in `session-set`. When `AdminCredentialsConfigured` is `False`, read the `transmission-auth` lines of the pod log, then delete the pod.

```yaml
spec:
  apiKeySecret: sonarr-api-key
  apiHealthCheck:
    enabled: true
    intervalSeconds: 30
```

**Health and queue observation.** For Sonarr, Radarr, Lidarr, and Prowlarr, each poll also reads the health report of the app.
An error entry sets `AppHealthy` to `False` with reason `HealthErrors`.
The message names the health checks, not their text, because that text can hold paths and keys. Read the details in the app UI.
`status.healthWarningCount` counts the warning entries.
An app with no `apiKeySecret` reports `AppHealthy` `Unknown` with reason `MissingApiKey`.

For Sonarr, Radarr, and Lidarr, the poll also reads the whole download queue and reports the `QueueObserved` condition.
A queue that the operator cannot read in full reports `Unknown`, and the counts keep their last values.

The operator exports these metrics:

| Metric | Labels |
|---|---|
| `servarr_operator_queue_items` | `namespace`, `app`, `app_type`, `state`, `status` |
| `servarr_operator_transmission_torrents` | `namespace`, `app`, `error` |
| `servarr_operator_api_observation_success` | `namespace`, `app`, `source` |
| `servarr_operator_api_observation_last_success_timestamp_seconds` | `namespace`, `app`, `source` |

A count does not show how long one item waits. Combine a sustained count with a fresh observation:

```promql
min_over_time(servarr_operator_queue_items{state="importBlocked"}[24h]) > 0
  and on (namespace, app)
time() - servarr_operator_api_observation_last_success_timestamp_seconds{source="queue"} < 900
```

**Transmission download-client self-heal.** For `Transmission`-type apps, `apiHealthCheck.enabled: true` also turns on detection of torrents whose on-disk data has gone missing -- e.g. an external cleanup job deleted files a torrent still references in its session, and it starts reporting `"No data found!"`. Unlike the general health check above, this does **not** require `apiKeySecret` (Transmission auth uses `adminCredentials` instead, if configured).

Each reconcile, the operator: detects torrents reporting a local data error, and triggers Transmission's own `torrent-verify` to re-check the files. Detection alone -- the `DownloadDataMissing` Warning Event and the `DownloadDataHealthy` status condition -- only needs `apiHealthCheck.enabled`. Actually **removing** a torrent confirmed still missing its data after the verify additionally requires `apiHealthCheck.autoRemoveOrphanedTorrents: true` -- a separate, destructive opt-in (deliberately not named `autoRemove`, unlike this CRD's sync-block `autoRemove` fields below, which default to `true` and mean the much milder "deregister on CR delete"), so upgrading to a version with self-heal (or copying `enabled: true` from these docs) never starts deleting torrent entries without explicit consent. With `autoRemoveOrphanedTorrents` left at its default `false`, a confirmed-orphaned torrent is reported (as `MissingDataDetected`, "confirmed orphaned") but left alone. When `autoRemoveOrphanedTorrents: true`, the operator removes it (never the same pass it was detected, and never while Transmission is still hash-checking it) -- only Transmission's bookkeeping entry is removed, on-disk data is never deleted.

The self-heal pass honors `intervalSeconds` for every `DownloadDataHealthy` status, including `False` and `Unknown`. A torrent that stays in a local data error is verified at most once per interval, not on every reconcile. The `DownloadDataHealthy` condition uses these reasons: `NoStaleData`, `DataRecovered`, `MissingDataDetected`, `DownloadDirUnavailable`, `MissingHashString`, `CredentialReadError` (the message names why `adminCredentials` could not be read), and `RemediationRpcError` (a Transmission call failed during the pass).

```yaml
spec:
  app: Transmission
  adminCredentials:
    secretName: transmission-admin
  apiHealthCheck:
    enabled: true
    autoRemoveOrphanedTorrents: true
```

---

### `backup`

**Type:** `BackupSpec` -- **Optional**

Configures automated backups via the application's API. Only supported for Servarr v3 apps: Sonarr, Radarr, Lidarr, and Prowlarr. Requires `apiKeySecret` to be set.

| Sub-field | Type | Default |
|---|---|---|
| `enabled` | `bool` | `false` |
| `schedule` | `string` | `""` |
| `retentionCount` | `uint32` | `5` |

The `schedule` field accepts a standard cron expression.

```yaml
spec:
  apiKeySecret: sonarr-api-key
  backup:
    enabled: true
    schedule: "0 3 * * *"
    retentionCount: 7
```

---

### `imagePullSecrets`

**Type:** `[]string` -- **Optional**

Names of Kubernetes Secrets for private container registry authentication. Each name references a Secret of type `kubernetes.io/dockerconfigjson` in the same namespace.

```yaml
spec:
  imagePullSecrets:
    - ghcr-credentials
    - docker-hub-credentials
```

---

### `podAnnotations`

**Type:** `map[string]string` -- **Optional**

Additional annotations added to the pod template in the generated Deployment. Useful for integrations like Prometheus scraping, service meshes, or backup tools.

```yaml
spec:
  podAnnotations:
    prometheus.io/scrape: "true"
    prometheus.io/port: "9090"
```

---

### `gpu`

**Type:** `GpuSpec` -- **Optional**

GPU device passthrough for hardware-accelerated transcoding. When set, the operator adds the corresponding device plugin resource to the container's resource limits and requests.

| Sub-field | Type | Resource Added |
|---|---|---|
| `nvidia` | `int32` | `nvidia.com/gpu` |
| `intel` | `int32` | `gpu.intel.com/i915` |
| `amd` | `int32` | `amd.com/gpu` |

Each field specifies the count of GPU devices to request.

```yaml
spec:
  gpu:
    intel: 1
```

```yaml
spec:
  gpu:
    nvidia: 1
```

---

### Sync into another namespace

`namespaceScope` of a sync block can name a namespace that is not the namespace of the app.
`subgenSync` is the exception: it refuses every other namespace.
That namespace must allow it with an annotation on its `Namespace` object.
The value is the namespace of the syncing app, or a list of names with commas between them.

```bash
kubectl annotate namespace media servarr.dev/allow-sync-from=infra
```

Without the annotation, the sync condition is `False` with reason `NamespaceNotAllowed`.
The operator needs `get` on `namespaces`, so upgrade the chart with the operator.
An operator that watches one namespace has no such permission, and reports `NamespaceCheckFailed`.
If you remove the annotation, the sync stops and the entries that it made stay.
A delete of an app in that namespace then does not reach the instance, so remove its entry by hand.
A new or removed annotation takes effect at the next reconcile, within five minutes.
A sync within one namespace needs no annotation.

A sync into another namespace also needs network traffic between the apps.
The default `NetworkPolicy` of each app blocks it, where the network plugin enforces policy.
Add policies for each direction that the apps use (#1153).
Prowlarr also needs the reverse direction, because Sonarr, Radarr and Lidarr call Prowlarr to search.
This example opens one direction:

```yaml
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata: { name: bazarr-to-media, namespace: infra }
spec:
  podSelector: { matchLabels: { app.kubernetes.io/instance: bazarr } }
  policyTypes: [Egress]
  egress:
    - to: [{ namespaceSelector: { matchLabels: { kubernetes.io/metadata.name: media } } }]
---
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata: { name: sonarr-from-infra, namespace: media }
spec:
  podSelector: { matchLabels: { app.kubernetes.io/instance: sonarr } }
  policyTypes: [Ingress]
  ingress:
    - from: [{ namespaceSelector: { matchLabels: { kubernetes.io/metadata.name: infra } } }]
```

---

### `prowlarrSync`

**Type:** `ProwlarrSyncSpec` -- **Optional**

Configures Prowlarr cross-app synchronization. Only applies to `Prowlarr`-type apps. When enabled, the operator discovers Sonarr, Radarr, and Lidarr instances in the target namespace and registers them as applications in Prowlarr for indexer sync.

| Sub-field | Type | Default |
|---|---|---|
| `enabled` | `bool` | `false` |
| `namespaceScope` | `string` | Same namespace as the Prowlarr CR |
| `autoRemove` | `bool` | `true` |

When `autoRemove` is true, apps are removed from Prowlarr when their corresponding ServarrApp CRs are deleted.
An application is removed only when its host is `<service>.<namespace>.svc` of the synced namespace, so one that you added with another host stays.

A deleted app is also removed from a Prowlarr of another namespace whose `namespaceScope` names its namespace, when the operator watches every namespace.
While such a Prowlarr cannot be reached, the deleted app stays, and its `CleanupFailed` Event names the instance.
An instance with no `apiKeySecret`, or with a missing Secret, can keep the registration. The deleted app gets a `CleanupSkipped` Warning Event, and the delete goes on.
To release the app, repair that instance, or set `enabled: false` in its sync settings.
With `autoRemove: false`, the delete of an app leaves its entry in place.

```yaml
spec:
  app: Prowlarr
  apiKeySecret: prowlarr-api-key
  prowlarrSync:
    enabled: true
    autoRemove: true
```

---

### `seerrSync`

**Type:** `SeerrSyncSpec` -- **Optional**

Configures Seerr cross-app synchronization. Only applies to `Seerr`-type apps. When enabled, the operator discovers Sonarr and Radarr instances in the target namespace and registers them as servers in Seerr with correct `is4k`/`isDefault` flags.

Seerr makes its own API key. Finish the setup of Seerr, copy the key from Settings > General, and put it into the Secret of `apiKeySecret`.

| Sub-field | Type | Default |
|---|---|---|
| `enabled` | `bool` | `false` |
| `namespaceScope` | `string` | Same namespace as the Seerr CR |
| `autoRemove` | `bool` | `true` |

When `autoRemove` is true, servers are removed from Seerr when their corresponding ServarrApp CRs are deleted.
A server is removed only when its host is `<service>.<namespace>.svc` of the synced namespace, so a server that you added with another host stays.

On a server that Seerr already has, the sync sets the name, host, port, key, SSL and 4K flag.
A new server becomes the default only when it is a main instance, with no `instance` or with `4k`, and no server of its kind is the default.
4K servers have their own default.
The `SeerrSyncReady` message names each server that has no profile or folder yet.
It sets the profile and folder only when `appConfig` gives them.

A deleted app is also removed from a Seerr of another namespace whose `namespaceScope` names its namespace, when the operator watches every namespace.
While such a Seerr cannot be reached, the deleted app stays, and its `CleanupFailed` Event names the instance.
An instance with no `apiKeySecret`, or with a missing Secret, can keep the registration. The deleted app gets a `CleanupSkipped` Warning Event, and the delete goes on.
To release the app, repair that instance, or set `enabled: false` in its sync settings.
With `autoRemove: false`, the delete of an app leaves its entry in place.

```yaml
spec:
  app: Seerr
  apiKeySecret: seerr-api-key
  seerrSync:
    enabled: true
    autoRemove: true
```

---

### `bazarrSync`

**Type:** `BazarrSyncSpec` -- **Optional**

Configures Bazarr cross-app synchronization. Only applies to `Bazarr`-type apps. When enabled, the operator discovers Sonarr and Radarr instances in the target namespace and registers them in Bazarr for subtitle management. The operator manages Bazarr's API key automatically -- no `apiKeySecret` is required.

| Sub-field | Type | Default |
|---|---|---|
| `enabled` | `bool` | `false` |
| `namespaceScope` | `string` | Same namespace as the Bazarr CR |
| `autoRemove` | `bool` | `true` |

Bazarr holds one Sonarr and one Radarr. The operator writes the primary app: the one with no `spec.instance`, then the first by name. When the primary has no readable API key, the operator writes no other app in its place, and `BazarrSyncReady` is False. The message of `BazarrSyncReady` names each app that was skipped, and why.

When `autoRemove` is true, Sonarr/Radarr are disabled in Bazarr when their corresponding ServarrApp CRs are deleted.

```yaml
spec:
  app: Bazarr
  bazarrSync:
    enabled: true
    autoRemove: true
```

---

### `subgenSync`

**Type:** `SubgenSyncSpec` -- **Optional**

Configures Subgen-to-Jellyfin synchronization. Only applies to `Subgen`-type apps. When enabled, the operator discovers a Jellyfin instance in the target namespace and injects its connection details (URL and API key) as environment variables into the Subgen Deployment for Whisper AI subtitle generation. When the namespace has more than one Jellyfin, the operator uses the one with no `spec.instance`, then the first by name. After a sync that works, the message of `SubgenSyncReady` names the others.

| Sub-field | Type | Default |
|---|---|---|
| `enabled` | `bool` | `false` |
| `namespaceScope` | `string` | Same namespace as the Subgen CR |

```yaml
spec:
  app: Subgen
  subgenSync:
    enabled: true
```

Subgen reads the Jellyfin API key from a Secret of its own namespace.
The operator refuses a `namespaceScope` that names another namespace.
When you turn `subgenSync` off, the operator removes the Jellyfin variables that the sync set.
A `JELLYFIN_SERVER` or `JELLYFIN_TOKEN` entry in `spec.env` wins over the sync.
The sync then does not set that variable, and the message of `SubgenSyncReady` names it.

---

### `maintainerrSync`

**Type:** `MaintainerrSyncSpec` -- **Optional**

Configures Maintainerr cross-app synchronization. Only applies to `Maintainerr`-type apps. When enabled, the operator discovers Sonarr, Radarr, Seerr, Tautulli, and Plex instances in the target namespace and registers them in Maintainerr. split4k Sonarr/Radarr instances are registered individually. Maintainerr needs no `apiKeySecret`. When you set one, the operator sends its key. Registration is idempotent: already-registered servers are skipped on subsequent reconciles.
With `autoRemove` (default `true`), a server, Seerr or Tautulli whose app is deleted is removed at the next sync.
The operator removes only an entry that it recorded when it registered the app, and only while the entry has the same address.
An entry that you added or changed stays.
The same applies to `cleanuparrSync` and `houndarrSync`.
Cleanuparr also loses the download client of a deleted Transmission app. Maintainerr holds one Seerr, one Tautulli and one Plex. For Seerr and Tautulli, the operator tries the instance with no `spec.instance` first, then the others by name, and syncs the first one that Maintainerr accepts. The message of `MaintainerrSyncReady` names each app that was skipped, and why. Plex is configured only with `plexTokenSecret`, and only the primary one. Without the token, the message does not name a Plex app. Sync results are reported via the `MaintainerrSyncReady` status condition.

| Sub-field | Type | Default | Description |
|---|---|---|---|
| `enabled` | `bool` | `false` | Enable Maintainerr cross-app sync |
| `namespaceScope` | `string` | Same namespace as the Maintainerr CR | Namespace to discover companion apps in |
| `plexTokenSecret` | `string` | -- | Name of a Secret containing a `plex-token` key (a plex.tv auth token). When set, the operator auto-configures Plex in Maintainerr.

```yaml
spec:
  app: Maintainerr
  maintainerrSync:
    enabled: true
    # optional: plexTokenSecret: my-plex-token
```

---

### `cleanuparrSync`

**Type:** `CleanuparrSyncSpec` -- **Optional**

Configures Cleanuparr cross-app synchronization. Only applies to `Cleanuparr`-type apps. When enabled, the operator discovers Sonarr, Radarr, and Lidarr instances in the target namespace and registers them in Cleanuparr via its JSON `ArrConfigController` API. Reuses `apiKeySecret` (below) for Cleanuparr's own API key. With `adminCredentials`, the operator makes no random key for Cleanuparr. Set `adminCredentials` and the operator gets the key from Cleanuparr (see [Cleanuparr first-run setup](#cleanuparr-first-run-setup)). Without `adminCredentials`, make the Secret yourself. Registration is idempotent: already-registered instances are skipped on subsequent reconciles. Sync results are reported via the `CleanuparrSyncReady` status condition.

| Sub-field | Type | Default |
|---|---|---|
| `enabled` | `bool` | `false` |
| `namespaceScope` | `string` | Same namespace as the Cleanuparr CR |
| `downloadClients.enabled` | `bool` | `false` |
| `downloadClients.transmissionRefs` | `[]string` | `[]` (all Transmission apps) |

```yaml
spec:
  app: Cleanuparr
  apiKeySecret: cleanuparr-api-key
  cleanuparrSync:
    enabled: true
    downloadClients:
      enabled: true
```

`downloadClients` registers each Transmission app in Cleanuparr's own namespace as a download client.
`namespaceScope` does not apply to it.
With an empty `transmissionRefs`, a Transmission app that you add later is registered too.
It gives Cleanuparr the RPC credentials of the app, and so the power to remove its torrents and data.
The operator reads the credentials from `adminCredentials`, or from the deprecated `appConfig.transmission.auth`.
It does not register an app that sets its credentials in `env`.
An update keeps the enabled state and the HTTP authentication settings that you set in Cleanuparr.

The operator changes only the clients that it created.
It records their ids in the `<app>-download-clients` ConfigMap.
If a client with the same name already exists, `CleanuparrSyncReady` reports the conflict. Delete or rename that client in Cleanuparr.
The operator removes the client of a deleted Transmission app, unless `cleanuparrSync.autoRemove` is `false`. It removes no client when you disable the sync.
After a node restart, one `Connection refused` result is normal while Transmission starts.

---

### `downloadLoopDetection`

**Type:** `DownloadLoopDetectionSpec` -- **Optional**

For `Sonarr`, `Radarr`, and `Lidarr`. The operator reads the history of the app and reports the items that it downloads again and again.
It only reads from the app.

| Sub-field | Type | Default |
|---|---|---|
| `enabled` | `bool` | `false` |
| `pollIntervalSeconds` | `uint32` | `900` (300 to 86400) |
| `windowDays` | `uint32` | `7` (1 to 30) |
| `minimumGrabs` | `uint32` | `3` (2 to 100) |
| `reportLimit` | `uint32` | `20` (1 to 100) |
| `tagDetectedItems` | `bool` | `false` |

```yaml
spec:
  app: Sonarr
  apiKeySecret: sonarr-api-key
  downloadLoopDetection:
    enabled: true
```

`DownloadLoopsHealthy` is `False` when an item reached `minimumGrabs` grabs inside the window.
`DownloadLoopsObserved` is `Unknown` when the history read failed. The last verdict and report stay.
A release that is grabbed again after a failure, an upgrade deletion, a reject, or an import counts again.

The operator writes the report only when its findings change.
`windowStart` and `windowEnd` show the read that last changed it.

The `<app>-download-loops` ConfigMap holds the report as `report.json`.
Each entry has a `kind`:

| Kind | Between the grabs |
|---|---|
| `failed` | A download failed. |
| `upgrade` | The app deleted a file to upgrade it. |
| `reject` | A download was ignored, or an album import was incomplete. |
| `mixed` | More than one of these. |
| `unknown` | None of these. |

The report holds release titles, so give read access to the ConfigMap with that in mind.
A `DownloadLoopDetected` Event appears when items start to loop.
One Event names up to 3 of the new items and counts the others.
The Event is best effort. The conditions and the report are the record.
Detection needs `apiKeySecret`.
If the window holds more than 10,000 records, the read fails. Lower `windowDays`.
The metric `servarr_operator_looping_items{namespace,app,app_type,kind}` counts the looping items.

When `tagDetectedItems` is `true`, the operator adds a `looping` tag to the parent entity of each detected item.
Sonarr tags the series, Radarr the movie, and Lidarr the artist.
The operator keeps every existing tag and never removes one.
To add a tag, the operator reads the series, movie, or artist and writes the whole item back.
The *arr app has no revision check, so a change that you make in its UI in the same moment can be lost.
A tag write failure is visible and does not remove the detection result.
A `DownloadLoopTagFailed` Event appears when a tag write fails.

---

### `houndarrSync`

**Type:** `HoundarrSyncSpec` -- **Optional**

Configures Houndarr cross-app synchronization. Only applies to `Houndarr`-type apps. Houndarr has no JSON registration API, so the operator logs in as `adminCredentialsSecret`'s username/password and drives its session/CSRF-protected settings form on every reconcile -- this is a stopgap pending a proper upstream JSON API (tracked separately). Registration is idempotent: already-registered instances are skipped. Sync results are reported via the `HoundarrSyncReady` status condition.

| Sub-field | Type | Default |
|---|---|---|
| `enabled` | `bool` | `false` |
| `namespaceScope` | `string` | Same namespace as the Houndarr CR |
| `adoptExistingRegistrations` | `bool` | `false` |
| `searchDefaults.missingEnabled` | `bool` | `true` |
| `searchDefaults.cutoffEnabled` | `bool` | `true` |
| `searchDefaults.upgradeEnabled` | `bool` | `true` |
| `searchDefaults.batchSize` | `uint32`, 1 or more | Unset, so Houndarr uses its default |
| `searchDefaults.hourlyCap` | `uint32` | Unset, so Houndarr uses its default |
| `searchDefaults.sonarrSearchMode` | `episode` or `season_context` | Unset, so Houndarr uses its default |
| `adminCredentialsSecret` | `string` | Legacy fallback. Secret with `username`/`password` keys for Houndarr's own login |

The operator reads the admin credentials from the generic `adminCredentials.secretName` when it is set.
The legacy `adminCredentialsSecret` is the fallback for installations that predate the generic reference (#786).
When both are set, they must name the same Secret; the webhook rejects a mismatch.

```yaml
spec:
  app: Houndarr
  adminCredentials:
    secretName: houndarr-admin
  houndarrSync:
    enabled: true
```

`searchDefaults` applies when the operator registers an instance (#924).
For an instance that the operator already manages, only the three search modes apply.
To change the search modes, the operator reads the edit form of the instance and sends the whole form back.
Houndarr has no revision check, so a change that you make in the UI in the same moment can be lost.
`batchSize`, `hourlyCap`, and `sonarrSearchMode` do not change on an existing instance.
The operator keeps a mapping from the source app UID to the Houndarr instance ID in a ConfigMap owned by the Houndarr CR.
When `adoptExistingRegistrations` is `true`, the operator adopts instances that exist by name only, after checking that the name, kind, and URL match the discovered app.
When `adoptExistingRegistrations` is `false`, or when the identity does not match, the instance stays unmanaged and the `ExistingRegistrationUnmanaged` condition names it.
One case ignores the `false` value: the operator started a registration and did not save the instance ID.
The operator then adopts that instance when its identity matches, unless Houndarr refused the registration.
The same condition names an instance that lost its app, which happens when you rename it in Houndarr and the operator cannot tell that it belongs to the app.
The mapping also holds the last URL of the app that each instance had.
A renamed instance that still has that URL stays mapped after the URL of the app changes, unless another instance has the app name.
`ExistingRegistrationUnmanaged` then says that the instance has an old URL. Set the new URL in the Houndarr UI.
The same report covers an instance that keeps its name and has the old URL.
The operator does not record a URL that you type in Houndarr, so this proof does not cover it.
An instance that an earlier operator version registered has all search modes off. Turn them on in the Houndarr UI, or delete the instance so that the operator registers it again.

#### Houndarr first-run setup

A `Houndarr` app with `adminCredentials` gets its admin account from the operator (#786).
The operator never edits the `adminCredentials` Secret.
The `username` must have 3 to 32 characters, and the `password` must have at least 8 characters.

The operator takes these steps on each reconcile:

1. It reads the setup state of Houndarr. When no account exists, it makes one from the Secret.
2. It logs in with the credentials. The `BootstrapReady` condition becomes `True` after login works.

Sync waits until `BootstrapReady` is `True`.
The Gateway route of the app is not made until `BootstrapReady` is `True`.
An existing route stays in place.
The first-run setup routes of Houndarr need no login.
The operator sets a NetworkPolicy that limits these routes to the operator pods until the first login works (#786).
The `AdminAccountVerified` condition records that login, and a later `BootstrapReady` failure does not restrict the app again.
If you delete the data volume of the app, the restriction does not return.
The NetworkPolicy uses the `OPERATOR_NAMESPACE` env var, set via the downward API in the Helm chart, to identify the operator namespace.
When `OPERATOR_NAMESPACE` is not set, the restriction does not apply, so run a fresh install only in a network that you trust.
The restriction also does not apply with `networkPolicy: false` and no `networkPolicyConfig`.
In both cases, the operator publishes a `FirstRunRoutesOpen` Warning Event until it verifies a login.
When a NetworkPolicy of another owner has the name of the app, the Event is `FirstRunRoutesUnknown`.
When the operator cannot check or delete the old policy, the `StaleNetworkPolicyNotDeleted` Event names the risk.

The reasons of `BootstrapReady` when it is `False`:

| Reason | Meaning |
|---|---|
| `AdminCredentialsSecretMissing` | The Secret does not exist. |
| `AdminCredentialsSecretUnreadable` | The Kubernetes API did not let the operator read the Secret. |
| `AdminCredentialsIncomplete` | The Secret has no `username` or `password` key. |
| `BootstrapCredentialsInvalid` | The user name or password is outside the Houndarr limits. |
| `BootstrapSetupRejected` | Houndarr rejects the setup form. |
| `BootstrapCredentialsRejected` | Houndarr rejects the credentials of an existing account. |
| `BootstrapRecoveryRequired` | Houndarr has an account that the operator did not make. Verify the credentials or reset the account. |
| `BootstrapRateLimited` | Houndarr limits the request rate. The message names the time of the next attempt, at most one hour ahead. A changed Secret does not shorten the wait; a restart of the operator ends it. |
| `LoginCheckDeferred` | The status is `True` from an earlier login. A rate limit holds the next login check. |
| `HoundarrUnreachable` | Houndarr gives no answer. |
| `HoundarrUnexpectedResponse` | Houndarr gives an answer that the operator cannot use. |
| `ServiceUnavailable` | The operator cannot build the Houndarr Service URL. |

---

## MediaStack-Specific Fields

These fields are available on `StackApp` entries within a `MediaStack` spec, but not on standalone `ServarrApp` resources.

### `split4k`

**Type:** `bool` -- **Optional** -- **Default:** `false`

When true, the MediaStack controller creates both a standard and a 4K instance of this app. Only valid for Sonarr and Radarr. The 4K instance is created with `instance: "4k"` and inherits all fields from the parent StackApp entry.

```yaml
apiVersion: servarr.dev/v1alpha1
kind: MediaStack
metadata:
  name: media
spec:
  apps:
    - app: Sonarr
      split4k: true
      apiKeySecret: sonarr-api-key
```

This produces two child ServarrApp resources: `media-sonarr` and `media-sonarr-4k`.

### `split4kOverrides`

**Type:** `Split4kOverrides` -- **Optional**

Override fields applied only to the 4K instance when `split4k` is true.

| Sub-field | Type |
|---|---|
| `image` | `ImageSpec` |
| `resources` | `ResourceRequirements` |
| `persistence` | `PersistenceSpec` |
| `env` | `[]EnvVar` |
| `service` | `ServiceSpec` |
| `gateway` | `GatewaySpec` |

```yaml
spec:
  apps:
    - app: Radarr
      split4k: true
      split4kOverrides:
        resources:
          limits:
            cpu: "4"
            memory: 2Gi
        env:
          - name: CUSTOM_4K_SETTING
            value: "true"
```

---

## Full Example

```yaml
apiVersion: servarr.dev/v1alpha1
kind: ServarrApp
metadata:
  name: sonarr
  namespace: media
spec:
  app: Sonarr
  uid: 1000
  gid: 1000
  resources:
    limits:
      cpu: "2"
      memory: 1Gi
    requests:
      cpu: 250m
      memory: 256Mi
  persistence:
    volumes:
      - name: config
        mountPath: /config
        size: 5Gi
        storageClass: longhorn
    nfsMounts:
      - name: media
        server: nas.local
        path: /volume1/media
        mountPath: /media
  gateway:
    enabled: true
    parentRefs:
      - name: main-gateway
        namespace: gateway-system
    hosts:
      - sonarr.example.com
    tls:
      enabled: true
      certIssuer: letsencrypt-prod
  env:
    - name: TZ
      value: America/New_York
  apiKeySecret: sonarr-api-key
  apiHealthCheck:
    enabled: true
    intervalSeconds: 30
  backup:
    enabled: true
    schedule: "0 3 * * *"
    retentionCount: 7
  networkPolicyConfig:
    allowSameNamespace: true
    allowDns: true
    allowInternetEgress: false
```
