# servarr-operator

Kubernetes operator for managing Servarr media automation apps

`helm-docs` writes this file from `values.yaml`. Do not edit it by hand.

## Values

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| defaultConfigStorageClass | string | `""` | Default StorageClass for a protected config claim (#820). Protected claims are the /config volumes of Cleanuparr, Houndarr and Unpackerr, which keep an embedded SQLite database. An NFS-backed claim breaks SQLite locking, so the operator refuses to create one from the cluster default. Set this to a local or block-backed class, for example openebs-hostpath. Leave it empty to require an explicit storageClass or allowClusterDefault: true on each volume. |
| image.pullPolicy | string | `"IfNotPresent"` | Operator image pull policy |
| image.repository | string | `"ghcr.io/phaedrus1992/servarr-operator"` | Operator image repository |
| image.tag | string | `""` | Operator image tag. Empty means the chart `appVersion`. |
| nfd.enabled | bool | `false` | Install the Node Feature Discovery subchart |
| nfd.gpuRules.enabled | bool | `false` | Install the GPU NodeFeatureRules. Requires `nfd.enabled`. |
| nodeSelector | object | `{}` | Node selector of the operator pod |
| resources | object | `{"limits":{"cpu":"500m","memory":"256Mi"},"requests":{"cpu":"50m","memory":"64Mi"}}` | Resources of the operator container |
| tolerations | list | `[]` | Tolerations of the operator pod |
| watchAllNamespaces | bool | `false` | Watch all namespaces. By default the operator watches only its own namespace (Role/RoleBinding). Set to true to watch all namespaces (ClusterRole/ClusterRoleBinding). |
| webhook.enabled | bool | `true` | Serve the validating webhook |
| webhook.port | int | `9443` | Port the webhook server listens on. The container port, the Service targetPort, and the operator's own WEBHOOK_PORT all read this one value. Change it here, never in one place only — the API server reaches the webhook through the Service, so a mismatch makes every ServarrApp write fail under failurePolicy: Fail. |
