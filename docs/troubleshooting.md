# Troubleshooting

Common issues with the Servarr Operator, organized by symptom with diagnosis steps and fixes.

---

## 1. Operator Not Starting

### Symptom

The `servarr-operator` pod is in `CrashLoopBackOff` or `Error` state, or never reaches `Running`.

### Diagnosis

**Check pod status and logs:**

```bash
kubectl get pods -l app.kubernetes.io/name=servarr-operator
kubectl logs deploy/servarr-operator --previous
```

**Check RBAC resources:**

```bash
kubectl get clusterrole | grep servarr
kubectl get clusterrolebinding | grep servarr
kubectl get servarrapp -n <operator-namespace>
```

Look for errors like `is forbidden: User "system:serviceaccount:..." cannot` in the pod logs.

**Check if the CRD is installed:**

```bash
kubectl get crd servarrapps.servarr.dev
```

**Check for image pull errors:**

```bash
kubectl describe pod -l app.kubernetes.io/name=servarr-operator | grep -A5 Events
```

### Fix

**Missing ClusterRole or ClusterRoleBinding:** The operator needs permissions to manage Deployments, Services, PVCs, ConfigMaps, NetworkPolicies, and ServarrApp CRs across namespaces. Ensure the ClusterRole grants at least:

- `servarrapps.servarr.dev` -- all verbs
- `deployments.apps`, `services`, `configmaps`, `persistentvolumeclaims` -- get, list, watch, create, patch, update, delete
- `networkpolicies.networking.k8s.io` -- get, list, watch, create, patch, update, delete
- `events` -- create, patch
- `secrets` -- get (for API key reading)
- `customresourcedefinitions.apiextensions.k8s.io` -- get, scoped to `servarrapps.servarr.dev` and `mediastacks.servarr.dev` (for the read-only startup CRD staleness self-check)

Verify the ClusterRoleBinding references the correct ServiceAccount name and namespace.

**`StaleNetworkPolicyNotDeleted` Warning Event:** an app turned `networkPolicy` off, and the operator cannot delete the old policy.
Upgrade the Helm chart, which grants `get` and `delete` on NetworkPolicies, or delete the policy by hand.

**`CleanupFinalizerNotAdded` Warning Event:** the operator cannot list the ServarrApps, so an app can miss its Prowlarr or Seerr cleanup finalizer.
Grant the operator `list` on `servarrapps`, or correct the fault that the operator log names.
The next reconcile tries again.

**`CredentialsRolloutSkipped` Warning Event:** the operator cannot read the admin credentials Secret, so the pods do not roll when it changes.
Grant the operator `get` on Secrets, or correct the fault that the message names.
The next reconcile tries again.

**CRD not installed:** The operator does not install or register the CRD itself -- it only reads the installed CRD at startup to warn if it looks stale relative to the operator build. Install (or upgrade) the CRD manually:

```bash
servarr-operator crd | kubectl apply -f -
```

**Image pull errors:** Verify the image exists and pull secrets are configured on the operator Deployment (not the ServarrApp CR). For private registries, ensure an `imagePullSecrets` entry exists on the operator pod spec.

---

## 2. App Stuck in Not-Ready State

### Symptom

A `ServarrApp` resource shows `Ready: false` indefinitely. The managed Deployment exists but has 0 ready replicas.

```bash
kubectl get servarrapp
# NAME      APP        READY
# sonarr    Sonarr     false
```

### Diagnosis

**Check the Deployment and pod status:**

```bash
kubectl get deploy -l app.kubernetes.io/managed-by=servarr-operator
kubectl get pods -l app.kubernetes.io/managed-by=servarr-operator
kubectl describe pod <pod-name>
```

**Check ServarrApp conditions:**

```bash
kubectl get servarrapp <name> -o jsonpath='{.status.conditions}' | jq .
```

Look for `DeploymentReady: False` and `Degraded: True` conditions.

**Check probe failures:**

```bash
kubectl logs <pod-name>
kubectl describe pod <pod-name> | grep -A3 "Liveness\|Readiness"
```

**Check PVC binding:**

```bash
kubectl get pvc -l app.kubernetes.io/managed-by=servarr-operator
```

### Fix

**Probe misconfiguration:** Most apps have HTTP probes. Transmission and SSH bastion have TCP probes, and Transmission with credentials has `exec` probes. The initial delay, the period, and the HTTP path differ by app. The default timeout is 5 seconds, and the default failure threshold is 5. Some apps have slow startup or different health endpoints. Override in the CR:

```yaml
spec:
  probes:
    liveness:
      path: "/ping"
      initialDelaySeconds: 60
      periodSeconds: 10
    readiness:
      path: "/ping"
      initialDelaySeconds: 15
      periodSeconds: 5
```

For apps behind authentication (like Transmission with `auth` configured), the operator automatically switches to exec-based probes using `curl` with credentials. If you override probes manually, ensure they account for auth.

**Image pull errors:** Check if the image repository and tag are correct. If using a private registry, set `imagePullSecrets` on the ServarrApp CR:

```yaml
spec:
  imagePullSecrets:
    - my-registry-secret
```

Verify the secret exists:

```bash
kubectl get secret my-registry-secret
```

**PVC not bound:** PVCs stay `Pending` when the StorageClass does not exist or has no available capacity.

```bash
kubectl get pvc -l app.kubernetes.io/instance=<name>
kubectl describe pvc <name>-config
kubectl get storageclass
```

Either set a valid `storageClass` on the persistence volume or ensure the cluster default StorageClass is configured:

```yaml
spec:
  persistence:
    volumes:
      - name: config
        mountPath: /config
        size: 5Gi
        storageClass: local-path
```

---

## 3. Drift Detection Keeps Correcting

### Symptom

Operator logs repeatedly show `deployment drift detected, re-applying`. Events on the ServarrApp show `DriftDetected` warnings.

```bash
kubectl get events --field-selector reason=DriftDetected
```

### Diagnosis

**Check what is modifying the resources:**

```bash
kubectl get deploy <name> -o jsonpath='{.metadata.managedFields}' | jq '.[].manager'
```

If you see managers other than `servarr-operator`, something else is editing the resources.

**Check operator events:**

```bash
kubectl describe servarrapp <name> | grep -A2 DriftDetected
```

### Fix

The operator reconciles every 5 minutes and uses server-side apply to enforce the desired state. Any manual edits to operator-managed resources (Deployment, Service, PVC, NetworkPolicy, ConfigMap, HTTPRoute) are overwritten on the next reconcile cycle.

Do not edit these resources directly. Instead, edit the ServarrApp CR:

```bash
kubectl edit sa <name>
```

Common fields people try to change on the Deployment directly but should change on the CR:

| Want to change        | Edit in the CR under          |
|-----------------------|-------------------------------|
| Image tag             | `spec.image.tag`              |
| Resource limits       | `spec.resources.limits`       |
| Environment variables | `spec.env`                    |
| Replicas              | Not configurable (always 1)   |
| Volume mounts         | `spec.persistence`            |
| Security context      | `spec.security`               |

---

## 4. Gateway Routes Not Working

### Symptom

The ServarrApp has `gateway.enabled: true` but the app is not reachable via the expected hostname. No HTTPRoute or TCPRoute appears, or it exists but traffic does not reach the app.

### Diagnosis

**Check if Gateway API CRDs are installed:**

```bash
kubectl get crd httproutes.gateway.networking.k8s.io
kubectl get crd tcproutes.gateway.networking.k8s.io
kubectl get crd gateways.gateway.networking.k8s.io
```

**Check if the route was created:**

```bash
kubectl get httproute -l app.kubernetes.io/managed-by=servarr-operator
kubectl get tcproute -l app.kubernetes.io/managed-by=servarr-operator
```

**Check operator logs for route apply errors:**

```bash
kubectl logs deploy/servarr-operator | grep -i "route\|gateway\|HTTPRoute\|TCPRoute"
```

**Check the route status for accepted/attached conditions:**

```bash
kubectl get httproute <name> -o yaml
```

Look at `.status.parents[].conditions` for `Accepted: False` or `ResolvedRefs: False`.

**Check the Gateway itself:**

```bash
kubectl get gateway -A
kubectl describe gateway <gateway-name> -n <gateway-namespace>
```

### Fix

**Missing Gateway API CRDs:** Install the Gateway API CRDs before creating routes. The operator uses `gateway.networking.k8s.io/v1` for HTTPRoute and `gateway.networking.k8s.io/v1alpha2` for TCPRoute:

```bash
kubectl apply -f https://github.com/kubernetes-sigs/gateway-api/releases/latest/download/standard-install.yaml
```

**parentRefs misconfigured:** The `parentRefs` must reference an existing Gateway by both `name` and `namespace`. If the Gateway is in a different namespace than the ServarrApp, both fields are required:

```yaml
spec:
  gateway:
    enabled: true
    parentRefs:
      - name: my-gateway
        namespace: gateway-system
    hosts:
      - sonarr.example.com
```

If `namespace` is empty, the route assumes the Gateway is in the same namespace as the ServarrApp. Verify the Gateway exists at the referenced name and namespace.

**Hosts not matching:** The `hosts` array must contain hostnames that the Gateway listener is configured to accept. Check the Gateway's listener `hostname` or `allowedRoutes` configuration. If the Gateway uses a wildcard like `*.example.com`, the route host must be within that domain.

---

## 5. Backup Failures

### Symptom

The ServarrApp status shows backup errors, or backups never run despite being configured.

```bash
kubectl get servarrapp <name> -o jsonpath='{.status.backupStatus}' | jq .
```

Output shows `last_backup_result` containing an error message, or the field is absent entirely.

### Diagnosis

**Check if backup is configured correctly:**

```bash
kubectl get servarrapp <name> -o jsonpath='{.spec.backup}' | jq .
```

Ensure `enabled: true` and `schedule` is a valid cron expression.

**Check if apiKeySecret is set:**

```bash
kubectl get servarrapp <name> -o jsonpath='{.spec.apiKeySecret}'
```

**Verify the secret exists and contains the `api-key` field:**

```bash
kubectl get secret <secret-name>
kubectl get secret <secret-name> -o jsonpath='{.data.api-key}' | base64 -d
```

**Check operator logs for backup errors:**

```bash
kubectl logs deploy/servarr-operator | grep -i backup
```

**Verify the app API is reachable from the operator:**

```bash
kubectl run curl-test --rm -it --image=curlimages/curl -- \
  curl -s -H "X-Api-Key: <api-key>" http://<name>.<namespace>.svc:<port>/api/v3/system/backup
```

### Fix

**Missing apiKeySecret:** The backup feature requires `apiKeySecret` to be set on the CR. Create the secret and reference it:

```bash
kubectl create secret generic sonarr-api-key --from-literal=api-key=<your-api-key>
```

```yaml
spec:
  apiKeySecret: sonarr-api-key
  backup:
    enabled: true
    schedule: "0 3 * * *"
    retentionCount: 5
```

**App API not reachable:** Backups call the app via its in-cluster Service at `http://<name>.<namespace>.svc:<port>`. Verify the Service exists and the pod is running. DNS resolution issues can occur if CoreDNS is unhealthy or the NetworkPolicy blocks egress from the operator.

**App not a Servarr v3 type:** Only Sonarr, Radarr, Lidarr, and Prowlarr support the backup API (Servarr v3 `/api/v3/system/backup`). All other app types (Transmission, Sabnzbd, Tautulli, Seerr, Maintainerr, Jackett, Jellyfin, Plex, SshBastion, Bazarr, Subgen) do not support operator-managed backups. The operator silently ignores backup config for non-v3 app types.

### Sonarr logs `Failed to restore database` after a restore

Sonarr 4.0.19 can log `File already exists` at the first start after a restore.
It then stops, starts again, and loads the restored data.
Check the data in the app.
No action is necessary when it is correct.

---

## 6. NetworkPolicy Blocking Traffic

### Symptom

Pods managed by the operator cannot reach DNS, other pods in the namespace, or external services. The app itself works when NetworkPolicy is disabled but fails when enabled.

### Diagnosis

**Check if a NetworkPolicy exists for the app:**

```bash
kubectl get netpol -l app.kubernetes.io/managed-by=servarr-operator
kubectl describe netpol <name>
```

**Check the NetworkPolicy config on the CR:**

```bash
kubectl get servarrapp <name> -o jsonpath='{.spec.networkPolicyConfig}' | jq .
```

**Test DNS from the pod:**

```bash
kubectl exec <pod-name> -- nslookup google.com
```

**Check if same-namespace communication works:**

```bash
kubectl exec <pod-name> -- curl -s http://<other-service>.<namespace>.svc:<port>/
```

### Fix

**DNS egress not enabled:** The `allowDns` field defaults to `true` when using `networkPolicyConfig`, which permits UDP port 53 egress to pods labeled `k8s-app=kube-dns` in any namespace. If you have explicitly set it to false, or if your DNS pods use different labels, DNS resolution will fail:

```yaml
spec:
  networkPolicyConfig:
    allowDns: true
```

If your cluster DNS pods do not carry the `k8s-app=kube-dns` label (some distributions use different labels), add a custom egress rule targeting your DNS pods.

**Same-namespace ingress rules:** The `allowSameNamespace` field (defaults to `true`) permits ingress from any pod in the same namespace on the app's service ports. If disabled, other apps in the namespace (including Prowlarr sync) cannot reach this app:

```yaml
spec:
  networkPolicyConfig:
    allowSameNamespace: true
```

**Egress to external services blocked:** By default, `allowInternetEgress` is `false`. Apps that need to reach external APIs (indexers, download clients, metadata providers) require this to be enabled. When enabled, the operator blocks RFC 1918 ranges (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`) by default to prevent lateral movement:

```yaml
spec:
  networkPolicyConfig:
    allowInternetEgress: true
    deniedCidrBlocks:
      - "10.0.0.0/8"
      - "172.16.0.0/12"
      - "192.168.0.0/16"
```

**Gateway namespace ingress:** When `gateway.enabled` is true and `parentRefs` have a `namespace` set, the operator automatically adds an ingress rule allowing traffic from that namespace. If the gateway namespace is missing from `parentRefs`, the ingress rule will not be generated and gateway traffic will be blocked.

---

## 7. Prowlarr Sync Not Registering Apps

### Symptom

Prowlarr has `prowlarrSync.enabled: true` but discovered apps do not appear in Prowlarr's Settings > Apps page. Operator logs show `ProwlarrSyncComplete` with 0 apps synced.

### Diagnosis

**Check the Prowlarr sync config:**

```bash
kubectl get servarrapp <prowlarr-name> -o jsonpath='{.spec.prowlarrSync}' | jq .
```

**Check operator logs for sync details:**

```bash
kubectl logs deploy/servarr-operator | grep -i prowlarr
```

Look for `skipping app: failed to read API key` messages.

**List all ServarrApps in the target namespace:**

```bash
kubectl get servarrapp -n <target-namespace>
```

**Check which apps have apiKeySecret set:**

```bash
kubectl get servarrapp -n <target-namespace> -o custom-columns='NAME:.metadata.name,APP:.spec.app,API_KEY_SECRET:.spec.apiKeySecret'
```

### Fix

**Apps in a different namespace:** By default, Prowlarr sync discovers apps in the same namespace as the Prowlarr CR. If apps are in another namespace, set `namespaceScope`:

```yaml
spec:
  prowlarrSync:
    enabled: true
    namespaceScope: media-apps
```

The target namespace must also allow the sync with an annotation:

```bash
kubectl annotate namespace media-apps servarr.dev/allow-sync-from=<namespace of Prowlarr>
```

The operator must have RBAC permissions to list ServarrApps and read Secrets in the target namespace.

**Apps missing apiKeySecret:** Prowlarr sync only registers apps that have `apiKeySecret` configured. Apps without it are silently skipped because the operator cannot provide the API key to Prowlarr. Set `apiKeySecret` on each Sonarr/Radarr/Lidarr CR:

```yaml
spec:
  apiKeySecret: sonarr-api-key
```

The secret must contain an `api-key` data field:

```bash
kubectl create secret generic sonarr-api-key --from-literal=api-key=<key>
```

**Only Servarr v3 apps are discovered:** The sync only discovers Sonarr, Radarr, and Lidarr instances. Other app types (Sabnzbd, Transmission, Jellyfin, etc.) are not registered in Prowlarr.

**Prowlarr itself needs apiKeySecret:** The Prowlarr CR also requires `apiKeySecret` to authenticate against its own API for managing applications:

```yaml
apiVersion: servarr.dev/v1alpha1
kind: ServarrApp
metadata:
  name: prowlarr
spec:
  app: Prowlarr
  apiKeySecret: prowlarr-api-key
  prowlarrSync:
    enabled: true
```

---

## 8. Pod Keeps Restarting

### Symptom

The app pod enters a `CrashLoopBackOff` cycle or is repeatedly killed and restarted. The Deployment shows a high restart count.

```bash
kubectl get pods -l app.kubernetes.io/instance=<name>
# NAME            READY   STATUS             RESTARTS
# sonarr-abc123   0/1     CrashLoopBackOff   12
```

### Diagnosis

**Check the pod termination reason:**

```bash
kubectl describe pod <pod-name> | grep -A5 "Last State\|State:"
```

Look for `OOMKilled` (out of memory) or `Error` (exit code non-zero).

**Check resource usage vs limits:**

```bash
kubectl top pod <pod-name>
kubectl get servarrapp <name> -o jsonpath='{.spec.resources}' | jq .
```

**Check liveness probe timing:**

```bash
kubectl describe pod <pod-name> | grep -A3 Liveness
```

If the liveness probe fails during startup, Kubernetes kills the container before it finishes initializing.

**Check container logs from the previous crash:**

```bash
kubectl logs <pod-name> --previous
```

### Fix

**Resource limits too low:** The default resource limits are 1 CPU / 512Mi memory (requests: 100m CPU / 128Mi memory). Apps doing heavy indexing, library scans, or transcoding (Jellyfin) may need more:

```yaml
spec:
  resources:
    limits:
      cpu: "2"
      memory: "2Gi"
    requests:
      cpu: "250m"
      memory: "512Mi"
```

If the pod was `OOMKilled`, increase the memory limit. Check `kubectl describe pod` for the `reason: OOMKilled` indicator.

**Liveness probe timing too aggressive:** If the app takes longer than `initialDelaySeconds + (failureThreshold * periodSeconds)` to become healthy, the liveness probe kills it. With defaults (30s delay, 10s period, 3 failures), the pod has ~60 seconds to start responding. For slow-starting apps or first-run database migrations, increase the initial delay:

```yaml
spec:
  probes:
    liveness:
      initialDelaySeconds: 120
      periodSeconds: 10
      failureThreshold: 5
    readiness:
      initialDelaySeconds: 30
      periodSeconds: 5
```

Alternatively, switch the liveness probe to TCP if the HTTP endpoint is not available during initialization:

```yaml
spec:
  probes:
    liveness:
      probeType: Tcp
      initialDelaySeconds: 60
```

**Application-level crash:** If the container exits with a non-zero code and logs show application errors (database corruption, permission denied on config volume), the issue is not with the operator. Check file ownership matches the configured UID/GID (default: 65534/65534 for both LinuxServer and NonRoot profiles) and that the PVC has sufficient space.

---

## 9. MediaStack Orphan Cleanup Stuck

### Symptom

An app was removed or renamed in a `MediaStack`'s `spec.apps` list, but its old child `ServarrApp` is still around, or the stack's status shows an `OrphanCleanupHealthy: False` condition.

```bash
kubectl get ms <name> -o jsonpath='{.status.conditions}' | jq .
```

### Diagnosis

**Check the condition for the stuck child name(s):**

```bash
kubectl get ms <name> -o jsonpath='{.status.conditions[?(@.type=="OrphanCleanupHealthy")]}' | jq .
```

**Check operator logs for the detach failure:**

```bash
kubectl logs deploy/servarr-operator | grep -i orphan
```

### Fix

**PVC ownerReference detach failing:** Removing an app from `spec.apps` orphans its child `ServarrApp` (and the child's config PVC ownership is detached first, so cascading deletion of the CR doesn't take the PVC with it). If detaching the PVC's ownership doesn't unambiguously succeed, the operator skips deleting the orphaned `ServarrApp` that reconcile and retries on the next one, surfacing the stuck child names via the `OrphanCleanupHealthy` status condition instead of only a log line. The condition message tells you which case you're in:

- **"awaiting retry (may self-resolve)"** -- a transient failure (5xx, network, or the PVC already gone). Usually clears on its own within a few reconcile cycles; no action needed unless it persists.
- **"awaiting a manual permission fix (will not self-resolve on retry)"** -- a 401/403 on the PVC PATCH. This will not clear by waiting: check the operator's RBAC for `patch` on `persistentvolumeclaims`, whether its ServiceAccount token/credential is still valid, and whether a `ResourceQuota` or admission policy is rejecting the request.

**Nothing left to clean up:** Once the detach succeeds and the orphaned `ServarrApp` CR is deleted, `OrphanCleanupHealthy` returns to `True` and any stuck-child names are cleared from the condition message.

---

### A child app is refused

The stack status shows a `ChildrenApplied: False` condition when the API server refuses a child `ServarrApp`.
The condition message names each refused child.
For a denial by the operator webhook, the message gives the cause.
For an invalid object, the message names the field.
The stack applies the other apps.
A tier after the refused app waits, because the refused app is not ready.

```bash
kubectl get ms <name> -o jsonpath='{.status.conditions[?(@.type=="ChildrenApplied")]}' | jq .
```

Correct the cause in `spec.apps` or `spec.defaults` of the `MediaStack`.

### Transmission accepts requests without credentials

The `RpcAuthEnforced` condition is `False`, and a `RpcAuthNotEnforced` Warning Event is present.
`adminCredentials` is set, but the daemon did not ask for them.

```bash
kubectl get servarrapp <name> -o jsonpath='{.status.conditions[?(@.type=="RpcAuthEnforced")]}' | jq .
kubectl logs deploy/<name> | grep transmission-auth
```

The log of the start script names a failure to write `settings.json`.
A host AppArmor profile can also stop the daemon from reading the file.
The status `Unknown` means that the operator got another answer, or none.

### Transmission runs with other settings than the ServarrApp

The `TransmissionSettingsApplied` condition is `False`, and a `SettingsNotApplied` Warning Event is present.
The condition names the keys of `appConfig.transmission.settings` that the daemon reports with another value.
The start script of the pod failed to apply the settings again, and the daemon runs with the values of the image.

```bash
kubectl get servarrapp <name> -o jsonpath='{.status.conditions[?(@.type=="TransmissionSettingsApplied")]}' | jq .
kubectl logs deploy/<name> | grep transmission-auth
```

The log line `Could not apply the settings from the ServarrApp` gives the cause.
Delete the pod after you correct the cause.
The status `Unknown` means that the operator could not read the settings from the daemon.

## 10. Stuck Download Queues

### Symptom

A Transmission torrent stays in an error state and reports `"No data found!"`, even when it shows 100% done.
A Servarr app (Sonarr, Radarr, or Lidarr) cannot import a finished download, because its files are missing.

```bash
kubectl get servarrapp <name> -o jsonpath='{.status.conditions[?(@.type=="DownloadDataHealthy")]}' | jq .
```

### Diagnosis

**Check the `DownloadDataHealthy` condition:**

The condition `reason` names the state of the download data:

- `MissingDataDetected` -- the torrent reports missing data. The message shows whether it is `confirmed orphaned`.
- `DownloadDirUnavailable` -- every torrent in one download directory reports missing data. The directory may be unmounted. The operator skips removal for those torrents.
- `RemediationRpcError` -- a Transmission call failed during the last pass.
- `CredentialReadError` -- the operator cannot read `adminCredentials`. The message names the cause.

**Check for `DownloadDataMissing` events:**

```bash
kubectl get events --field-selector reason=DownloadDataMissing
```

**Check for jobs that delete download data:**

The operator does not delete download data.
A cron job or a script outside the operator can delete files that a torrent still references.
List the cron jobs that run in the cluster:

```bash
kubectl get cronjobs -A
```

**Check the `Degraded` condition for `BlocklistBlocksPeers`:**

Torrents that stall with 0 connected peers can come from a peer blocklist.
A Gateway replaces the source address of each peer with its own private pod address.
A blocklist that covers RFC 1918 space (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`) then rejects every peer.
The operator reports `Degraded` when the blocklist is on and a TCPRoute in the app namespace sends the peer port to the app.
It reads the blocklist state from Transmission when `apiHealthCheck.enabled` is `true`, and from `appConfig.transmission.settings` if not.
It does not read a UDPRoute, or a route in another namespace.

`Degraded` is `Unknown` with reason `BlocklistCheckFailed` when the operator cannot finish the check.

To fix it, turn the blocklist off in the Transmission preferences, or in the CR.
A `settings` map replaces every operator default. If the app has no `settings` map today, copy the values that you want to keep, such as `download-dir` and `incomplete-dir`.

```yaml
spec:
  appConfig:
    transmission:
      settings:
        blocklist-enabled: false
```

**Check the health check settings:**

```bash
kubectl get servarrapp <name> -o jsonpath='{.spec.apiHealthCheck}' | jq .
```

### Fix

**Missing data, not yet verified:** Set `apiHealthCheck.enabled: true` on the Transmission app.
Each reconcile, the operator triggers Transmission's `torrent-verify` on a torrent with missing data.
The operator verifies a torrent at most once per `intervalSeconds`.

**Data restored:** If you restore the files to the download directory, the next verify clears the error.
The condition then reports the `DataRecovered` reason.

**Confirmed orphaned torrent:** A torrent that stays missing its data after the verify is reported as `confirmed orphaned`.
The operator leaves it alone by default.
To remove the torrent entry, set `autoRemoveOrphanedTorrents` to `true`:

```yaml
spec:
  app: Transmission
  adminCredentials:
    secretName: transmission-admin
  apiHealthCheck:
    enabled: true
    autoRemoveOrphanedTorrents: true
```

The operator removes only Transmission's torrent entry.
It never deletes on-disk data.
It never removes a torrent in the same pass that detects it.

**Servarr app health check requires `apiKeySecret`:** For Sonarr, Radarr, Lidarr, and Prowlarr, `apiHealthCheck.enabled` needs `apiKeySecret` on the CR:

```yaml
spec:
  apiKeySecret: sonarr-api-key
  apiHealthCheck:
    enabled: true
    intervalSeconds: 30
```

## 11. Transmission RPC Accepts Requests Without Credentials

### Symptom

A `Transmission` app has `adminCredentials` set, but its RPC endpoint answers a request that carries no credentials.
The daemon may also log a read failure for `/config/settings.json`.

### Diagnosis

On the node, check for the distribution's AppArmor profile:

```bash
sudo aa-status | grep transmission
```

If the `transmission-daemon` profile is loaded, it is attached to `/usr/bin/transmission-daemon` and applies to the container's daemon.
The profile denies the read of `/config/settings.json`, so the daemon starts on its built-in defaults: the RPC IP whitelist is on and authentication is off.

The node audit log shows the denial:

```text
apparmor="DENIED" operation="open" class="file" profile="transmission-daemon"
  name="/config/settings.json" requested_mask="r" denied_mask="r"
```

### Fix

Unload the host profile. This is a host fix, not an operator setting:

```bash
sudo apparmor_parser -R /etc/apparmor.d/transmission
```

The operator does not set `appArmorProfile: RuntimeDefault`, because that stops every app container on a node where the kernel does not enforce AppArmor (#887).

## 12. Seerr Cannot Write Its Config

### Symptom

A Seerr pod that replaced an Overseerr pod restarts, and its log reports `permission denied` under `/app/config`.

### Diagnosis

Seerr runs as user `1000`. The config volume still belongs to the Overseerr user.

```bash
kubectl get events --field-selector reason=SeerrMigrationSkipped
```

That event means that the migration is requested, but `uid`, `gid`, `security`, or `existingClaimName` stops it.

### Fix

Set `appConfig.seerr.migrateConfigOwnership: true`.
See [Config file ownership](backup-restore.md#config-file-ownership) for the limits of this option.

## 12. Transmission Init Container Fails on `settings.json`

### Symptom

The `apply-settings` init container of a `Transmission` app with `adminCredentials` fails.
Its log says `the admin credentials are not in /config/settings.json`.

### Diagnosis

```bash
kubectl logs <pod-name> -c apply-settings
```

The log names the cause: the file is not readable JSON, or the container cannot write it.

### Fix

The usual cause is file ownership on an adopted volume.
Run `chown <uid>:<gid> settings.json` on the config volume, with the `uid` and `gid` of the app (default `65534`).
As an alternative, remove the file. Then delete the pod.
The operator stops the pod here because the daemon could start with RPC authentication off.

### A host AppArmor profile has the same effect

A node can load an AppArmor profile named `transmission-daemon` that also applies in the container.
The daemon then cannot read `settings.json`, and it accepts RPC requests without credentials.
The init container does not detect this.
Check the node with `sudo aa-status | grep transmission`, and remove the profile on the host.


## 13. Cleanuparr Bootstrap Does Not Finish

### Symptom

The `BootstrapReady` condition of a `Cleanuparr` app with `adminCredentials` is `False`.
The sync condition says `WaitingForBootstrap`.
The Gateway route is not made.

### Diagnosis

```bash
kubectl get servarrapp <name> -o jsonpath='{.status.conditions[?(@.type=="BootstrapReady")]}'
```

The `reason` names the step that stopped.
The table in [Cleanuparr first-run setup](configuration.md#cleanuparr-first-run-setup) lists each reason.

### Fix

1. `ApiKeyMismatch`: put the key of Cleanuparr in the `api-key` field of the Secret, or delete the Secret. The operator then makes it again.
2. `BootstrapRecoveryRequired`: open the Cleanuparr UI and finish the setup. The operator does not claim an account that it did not make.
3. `BootstrapCredentialsRejected`: change the `adminCredentials` Secret to the credentials of the account.
4. `BootstrapMfaRequired` or `BootstrapOidcOnly`: copy the API key from the Cleanuparr UI to the `apiKeySecret` Secret.
5. `AdminCredentialsSecretMissing` or `AdminCredentialsIncomplete`: make the Secret of `adminCredentials`, with non-empty `username` and `password` keys.
6. `AdminCredentialsSecretUnreadable`: check the RBAC of the operator for Secrets in the namespace. The operator tries again by itself.

### Note

While `BootstrapReady` is not `True`, the operator limits the first-run routes to its own pods with a NetworkPolicy (#973).
If the operator cannot reach Cleanuparr, check the operator pod label.
The chart sets it to `app.kubernetes.io/name: servarr-operator`.
A cluster that does not enforce NetworkPolicy leaves these routes open.

## 14. Cleanuparr Settings Are Not Applied

### Symptom

The `CleanuparrConfigReady` condition of a `Cleanuparr` app with `appConfig.cleanuparr` is `False`.
A feature is off in the Cleanuparr UI.

### Diagnosis

```bash
kubectl get servarrapp <name> -o jsonpath='{.status.conditions[?(@.type=="CleanuparrConfigReady")]}'
```

The `reason` names the step that stopped. The table in [`appConfig` variant `Cleanuparr`](configuration.md#variant-cleanuparr) lists each reason.

### Fix

1. `CompetingCleanupOwner`: suspend the CronJob `download-cleanup`, or turn off `apiHealthCheck.autoRemoveOrphanedTorrents` of the Transmission app. The operator then enables the features.
2. `PrerequisiteMissing`: register an *arr app and a download client in Cleanuparr. With `cleanuparrSync` on, the operator does this.
3. `ConfigurationRequired`: set `scanDirectories` and `orphanedDirectory` in the `orphanedFiles` entry. Each scan directory must be under the downloads volume of Cleanuparr.
4. `ConflictCheckFailed`: upgrade the operator chart. The operator needs `get` and `list` on `cronjobs`.
5. `ReadbackMismatch`: another writer changed the settings. Do not edit the managed sections in the Cleanuparr UI.

A `ConfigurationRequired` message can also name a `transmissionRef` of a cleanup rule.
Check that each `transmissionRef` of `seedingRules`, `deadTorrents`, and `unlinked` names a Transmission app that Cleanuparr has as a download client.
A `ReadbackMismatch` message names each rule that Cleanuparr does not hold, such as `stallRule/operator-stall`.
A message with `did not make` names a rule that you made with the same name as a rule in the spec.
Rename the rule in the spec, or delete the rule in Cleanuparr. The name match ignores case.
The operator never deletes a cleanup rule.
It turns off a rule that it made when the rule leaves the spec, and the rule stays in the Cleanuparr UI.
Cleanuparr accepts 0 or at least 3 strikes for a rule, and the webhook rejects other values.

## 15. Houndarr Bootstrap Does Not Finish

### Symptom

The `BootstrapReady` condition of a `Houndarr` app with `adminCredentials` is `False`.
The `HoundarrSyncReady` condition says `WaitingForBootstrap`.
The Gateway route is not made.

### Diagnosis

```bash
kubectl get servarrapp <name> -o jsonpath='{.status.conditions[?(@.type=="BootstrapReady")]}'
```

The `reason` names the step that stopped.
The table in [Houndarr first-run setup](configuration.md#houndarr-first-run-setup) lists each reason.

### Fix

1. `AdminCredentialsSecretMissing` or `AdminCredentialsIncomplete`: set `adminCredentials` to a Secret that has the `username` and `password` keys. For `AdminCredentialsSecretUnreadable`, check the RBAC rules of the operator and the health of the API server.
2. `BootstrapCredentialsInvalid`: the user name must have 3 to 32 characters, and the password must have at least 8 characters.
3. `BootstrapRecoveryRequired` or `BootstrapCredentialsRejected`: Houndarr has an account that the operator did not make. Verify the credentials, or reset the account in the Houndarr UI.
   Before the first login works, only the operator can reach the Service.
   Open the UI with `kubectl port-forward`.
4. `BootstrapSetupRejected`: Houndarr refused the setup form. Check the Houndarr pod log.
5. `BootstrapRateLimited`: Houndarr limits the request rate. The operator tries again at the time that the condition names. To try at once, restart the operator.

### Note

While `BootstrapReady` is not `True`, the operator limits the first-run setup routes to its own pods with a NetworkPolicy (#786).
If the operator cannot reach Houndarr, check the operator pod label.
The chart sets it to `app.kubernetes.io/name: servarr-operator`.
A cluster that does not enforce NetworkPolicy leaves these routes open.

## 16. FileServer or SshBastion Exits with "no hostkeys available"

### Symptom

The pod restarts again and again.
The log shows `UNPROTECTED PRIVATE KEY FILE` and `sshd: no hostkeys available -- exiting`.

### Cause

The pod sets `fsGroup: 0`, and Kubernetes then gives the files of a volume mode `0660` when it mounts the volume.
`sshd` refuses a private key that root owns and the group can read.
Versions 2.0.0 and earlier do not set the key modes again after the mount.

### Fix

Upgrade the operator.
The `generate-host-keys` init container sets each private host key to `0600` at every start, and the key itself does not change.
