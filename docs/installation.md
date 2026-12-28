# Installation

This guide covers installing the Servarr Operator Helm chart into a Kubernetes cluster.

## Prerequisites

1. **Kubernetes 1.27+** -- verify your cluster version:

   ```bash
   kubectl version --short
   ```

2. **Helm 3** -- verify Helm is installed:

   ```bash
   helm version
   ```

3. **cert-manager** (optional, required if webhooks are enabled) -- the operator uses
   cert-manager to provision TLS certificates for its validating webhook. Install it
   before the operator:

   ```bash
   kubectl apply -f https://github.com/cert-manager/cert-manager/releases/latest/download/cert-manager.yaml
   ```

4. **Gateway API CRDs** (optional, for ingress routing) -- if your `ServarrApp`
   resources will use Gateway API for HTTP routing, install the CRDs first:

   ```bash
   kubectl apply -f https://github.com/kubernetes-sigs/gateway-api/releases/latest/download/standard-install.yaml
   ```

5. **Velero** (optional, for volume-level backups) -- if you want to back up
   ServarrApp config PVCs at the volume level (in addition to the operator's
   built-in Servarr API backups), install Velero:

   ```bash
   helm repo add vmware-tanzu https://vmware-tanzu.github.io/helm-charts
   helm install velero vmware-tanzu/velero \
     --namespace velero --create-namespace \
     --set deployNodeAgent=true \
     --set "initContainers[0].name=velero-plugin-for-aws" \
     --set "initContainers[0].image=velero/velero-plugin-for-aws:v1.11.1" \
     --set "initContainers[0].volumeMounts[0].mountPath=/target" \
     --set "initContainers[0].volumeMounts[0].name=plugins"
   ```

   See [Backup and Restore](backup-restore.md#volume-level-backups-with-velero)
   for full configuration details including storage locations and schedules.

## Install CRDs

The operator's Custom Resource Definitions are packaged as a separate Helm chart.
This step requires cluster-admin privileges and only needs to be done once per
cluster.

```bash
helm install servarr-crds \
  oci://ghcr.io/phaedrus1992/servarr/servarr-crds
```

To configure the validating webhook, set the namespace where the operator will
be installed:

```bash
helm install servarr-crds \
  oci://ghcr.io/phaedrus1992/servarr/servarr-crds \
  --set operatorNamespace=servarr
```

To disable webhooks (removes the cert-manager dependency for CRDs):

```bash
helm install servarr-crds \
  oci://ghcr.io/phaedrus1992/servarr/servarr-crds \
  --set webhook.enabled=false
```

## Install the Operator

1. Create a namespace for the operator:

   ```bash
   kubectl create namespace servarr
   ```

2. Install the Helm chart:

   ```bash
   helm install servarr-operator \
     oci://ghcr.io/phaedrus1992/servarr/servarr-operator \
     --namespace servarr
   ```

   To pin a specific chart version:

   ```bash
   helm install servarr-operator \
     oci://ghcr.io/phaedrus1992/servarr/servarr-operator \
     --namespace servarr \
     --version 0.1.0
   ```

### Cluster-Scoped Mode

By default the operator watches only its own namespace and uses `Role`/`RoleBinding`
privileges. To watch all namespaces (requires `ClusterRole`/`ClusterRoleBinding`):

```bash
helm install servarr-operator \
  oci://ghcr.io/phaedrus1992/servarr/servarr-operator \
  --namespace servarr \
  --set watchAllNamespaces=true
```

The CRDs chart still requires a one-time cluster-admin install regardless of
which mode the operator runs in.

## Release Channels

The operator is published to `ghcr.io` in two channels: stable releases and
snapshot builds.

### Stable Releases

Stable versions are published when a Git tag (`v*`) is pushed. Both the
container image and Helm charts use semver (e.g. `1.0.0`):

```bash
# Install a specific stable release
helm install servarr-crds \
  oci://ghcr.io/phaedrus1992/servarr/servarr-crds \
  --version 1.0.0

helm install servarr-operator \
  oci://ghcr.io/phaedrus1992/servarr/servarr-operator \
  --namespace servarr \
  --version 1.0.0
```

Omitting `--version` installs the latest stable release.

### Snapshot Builds

Every push to `main` publishes a snapshot build. Container images are tagged
`snapshot` (floating) and `snapshot-YYYYMMDD` (date-stamped). Helm charts use
version `0.0.0-snapshot.YYYYMMDD`.

```bash
# Install the latest snapshot
helm install servarr-crds \
  oci://ghcr.io/phaedrus1992/servarr/servarr-crds \
  --version 0.0.0-snapshot.20260219

helm install servarr-operator \
  oci://ghcr.io/phaedrus1992/servarr/servarr-operator \
  --namespace servarr \
  --version 0.0.0-snapshot.20260219
```

To use the container image directly without Helm:

```bash
docker pull ghcr.io/phaedrus1992/servarr-operator:snapshot
# or a specific date:
docker pull ghcr.io/phaedrus1992/servarr-operator:snapshot-20260219
```

Snapshot builds older than 7 days are automatically cleaned up.

## Helm Values Reference

Below are the key values you can override. See `charts/servarr-operator/values.yaml`
for the full file.

### image

| Key | Default | Description |
|-----|---------|-------------|
| `image.repository` | `ghcr.io/phaedrus1992/servarr-operator` | Operator container image |
| `image.tag` | `""` (defaults to `appVersion`) | Image tag |
| `image.pullPolicy` | `IfNotPresent` | Image pull policy |

```bash
helm install servarr-operator \
  oci://ghcr.io/phaedrus1992/servarr/servarr-operator \
  --namespace servarr \
  --set image.tag=0.1.0
```

### resources

| Key | Default | Description |
|-----|---------|-------------|
| `resources.limits.cpu` | `500m` | CPU limit |
| `resources.limits.memory` | `256Mi` | Memory limit |
| `resources.requests.cpu` | `50m` | CPU request |
| `resources.requests.memory` | `64Mi` | Memory request |

### watchAllNamespaces

| Key | Default | Description |
|-----|---------|-------------|
| `watchAllNamespaces` | `false` | Watch all namespaces (uses ClusterRole/ClusterRoleBinding). Default is namespace-scoped (Role/RoleBinding). |

### defaultConfigStorageClass

| Key | Default | Description |
|-----|---------|-------------|
| `defaultConfigStorageClass` | `""` | StorageClass for a protected config claim (#820). |

Protected config claims are the `/config` volumes of Cleanuparr, Houndarr and Unpackerr, which
keep an embedded SQLite database. An NFS-backed claim breaks SQLite locking, so the operator
refuses to create one from the cluster default. Resolution order, highest first:

1. `existingClaimName` — the operator mounts that claim and creates nothing.
2. An explicit non-empty `storageClass` on the volume.
3. This operator setting.
4. `allowClusterDefault: true` on the volume, which accepts the cluster default on purpose.
5. Otherwise the claim is not created, and the ServarrApp reports `ConfigStorageReady=False`
   with reason `StorageClassRequired`.

The operator checks that the class exists before it creates a protected config claim. A class
that does not exist gives reason `StorageClassNotFound` and the claim is not created.

The default install holds a namespaced Role, so it cannot read cluster-scoped StorageClasses.
Without that permission the check is best-effort: the claim is created anyway and the app
reports `ConfigStorageReady=Unknown` with reason `StorageClassCheckFailed`, because a claim on
a nonexistent class stays Pending, which is recoverable. An install with
`watchAllNamespaces: true` holds the ClusterRole that grants this read. A namespaced install
needs its own ClusterRole and ClusterRoleBinding, because a Role cannot grant a cluster-scoped
resource.

Every other volume keeps its historical meaning: an empty `storageClass` means the cluster
default.

The operator cannot tell from the StorageClass API whether a class provides the locking the app
needs. Point this at local or block-backed storage, such as `openebs-hostpath` or `local-path`.

A claim is immutable, so this setting never changes an existing one.
A protected claim that already exists on another class publishes a `ConfigStorageMigrationAdvisory` Warning Event and reports `ConfigStorageReady=False` with reason `StorageClassMigrationRequired`.
Migrate it with the stopped-app procedure in [configuration](configuration.md#migrating-a-protected-config-claim-off-nfs).

### webhook

| Key | Default | Description |
|-----|---------|-------------|
| `webhook.enabled` | `true` | Enable the validating admission webhook |
| `webhook.port` | `9443` | Port the webhook server listens on. Drives the container port, the Service target, and the operator's `WEBHOOK_PORT` together. |
| `webhook.certIssuer` | `selfsigned-issuer` | cert-manager issuer name |
| `webhook.certIssuerKind` | `ClusterIssuer` | cert-manager issuer kind |

The operator refuses to start when a webhook variable is set to a value it cannot use. That covers
an unparseable or zero `WEBHOOK_PORT`, an unrecognized `WEBHOOK_ENABLED`, and an empty
`WEBHOOK_TLS_DIR`, `WEBHOOK_TLS_CERT`, or `WEBHOOK_TLS_KEY`. A webhook that cannot bind its port
or load its certificate also stops the operator.

This is deliberate. The validating webhook uses `failurePolicy: Fail`, so a webhook that is
running but wrong rejects every `ServarrApp` write in the cluster while the pod still reports
Ready. A pod that restarts and states the reason is easier to diagnose than one that looks
healthy. Leave a variable unset to take its default.

The `MediaStack` webhook uses `failurePolicy: Ignore`.
An operator that does not serve it yet, during an upgrade, then does not block a `MediaStack`.
The `ServarrApp` webhook still checks each app that a stack makes.
A `MediaStack` is also admitted while the webhook cannot answer.
The operator then sets `Valid` to false for a bad `nfs.storageSize`.

To disable webhooks (removes the cert-manager dependency):

```bash
helm install servarr-operator \
  oci://ghcr.io/phaedrus1992/servarr/servarr-operator \
  --namespace servarr \
  --set webhook.enabled=false
```

### nodeSelector and tolerations

| Key | Default | Description |
|-----|---------|-------------|
| `nodeSelector` | `{}` | Node selector labels for pod scheduling |
| `tolerations` | `[]` | Tolerations for pod scheduling |

```bash
helm install servarr-operator \
  oci://ghcr.io/phaedrus1992/servarr/servarr-operator \
  --namespace servarr \
  --set nodeSelector.kubernetes\\.io/arch=amd64
```

### defaultImages

Default container images for each managed application. These are used when a
`ServarrApp` resource does not specify an explicit image. The full list of defaults:

<!-- BEGIN image-defaults: generated by scripts/sync-image-defaults.sh -->
| App | Repository | Tag |
|-----|-----------|-----|
| sonarr | `linuxserver/sonarr` | `4.0.19` |
| radarr | `linuxserver/radarr` | `7.0.3` |
| lidarr | `linuxserver/lidarr` | `3.1.0` |
| prowlarr | `linuxserver/prowlarr` | `3.1.0` |
| sabnzbd | `linuxserver/sabnzbd` | `5.1.3` |
| transmission | `linuxserver/transmission` | `4.1.4` |
| tautulli | `linuxserver/tautulli` | `2.19.1` |
| seerr | `ghcr.io/seerr-team/seerr` | `v3.5.2` |
| maintainerr | `ghcr.io/maintainerr/maintainerr` | `3.34.0` |
| jackett | `linuxserver/jackett` | `0.25.204` |
| bazarr | `linuxserver/bazarr` | `1.6.3` |
| subgen | `mccloud/subgen` | `2026.12.14` |
| unpackerr | `ghcr.io/unpackerr/unpackerr` | `v1.1.1` |
| cleanuparr | `ghcr.io/cleanuparr/cleanuparr` | `2.11.5` |
| houndarr | `ghcr.io/av1155/houndarr` | `v1.14.0` |
| jellyfin | `linuxserver/jellyfin` | `10.11.11` |
| plex | `linuxserver/plex` | `1.43.5` |
| file-server | `ghcr.io/phaedrus1992/servarr-file-server` | `1.10.0-r2` |
| ssh-bastion | `quay.io/panubo/sshd` | `1.10.0` |
<!-- END image-defaults -->

To override a default image:

```bash
helm install servarr-operator \
  oci://ghcr.io/phaedrus1992/servarr/servarr-operator \
  --namespace servarr \
  --set defaultImages.sonarr.tag=4.0.17
```

## Verify the Installation

1. Check that the operator pod is running:

   ```bash
   kubectl get pods -n servarr
   ```

   Expected output:

   ```
   NAME                                 READY   STATUS    RESTARTS   AGE
   servarr-operator-xxxxxxxxxx-xxxxx    1/1     Running   0          30s
   ```

2. Check the operator logs:

   ```bash
   kubectl logs -n servarr deployment/servarr-operator
   ```

3. If webhooks are enabled, verify the certificate was issued:

   ```bash
   kubectl get certificate -n servarr
   ```

## Upgrading

1. Upgrade CRDs first (if the new version includes CRD changes):

   ```bash
   helm upgrade servarr-crds \
     oci://ghcr.io/phaedrus1992/servarr/servarr-crds
   ```

2. Upgrade the operator:

   ```bash
   helm upgrade servarr-operator \
     oci://ghcr.io/phaedrus1992/servarr/servarr-operator \
     --namespace servarr
   ```

   To upgrade to a specific version:

   ```bash
   helm upgrade servarr-operator \
     oci://ghcr.io/phaedrus1992/servarr/servarr-operator \
     --namespace servarr \
     --version 1.1.0
   ```

3. Verify the rollout completed:

   ```bash
   kubectl rollout status deployment/servarr-operator -n servarr
   ```

Upgrading from a specific release line? See [Upgrading from 1.2.x to 1.3.x](upgrade-1.3.md) for
version-specific migration steps (manifest renames, Helm value renames, and other upgrade-time
gotchas beyond the generic steps above).

### `--reuse-values` can pin you to an old default image

`helm upgrade --reuse-values` reuses the *entire* previous release's computed values, not just
what you passed via `--set`/`-f`. If you never set `defaultImages.<app>` yourself, that value
still came from the old chart's `values.yaml` default -- and `--reuse-values` freezes it, so a
routine upgrade won't pick up the new chart's bumped image tag for that app.

The operator detects this and publishes a `StaleDefaultImage` Warning Event
(`kubectl describe servarrapp <name>`) when a `defaultImages.<app>` value no longer matches the
running operator's own built-in default. To avoid it in the first place, use
`--reset-then-reuse-values` (Helm 3.14+) instead of `--reuse-values`: it resets values to the new
chart's defaults first, then reapplies only what you actually passed via `--set`/`-f` on top.

```bash
helm upgrade servarr-operator \
  oci://ghcr.io/phaedrus1992/servarr/servarr-operator \
  --namespace servarr \
  --reset-then-reuse-values
```

## Uninstalling

1. Remove the Helm release:

   ```bash
   helm uninstall servarr-operator --namespace servarr
   ```

2. Optionally delete the namespace:

   ```bash
   kubectl delete namespace servarr
   ```

   Note: CRDs are not removed by `helm uninstall`. To remove them manually:

   ```bash
   kubectl get crds -o name | grep servarr.dev | xargs kubectl delete
   ```
