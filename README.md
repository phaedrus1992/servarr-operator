# Servarr Operator

A Kubernetes operator for declaratively managing media automation applications.
Define your Sonarr, Radarr, Jellyfin, Transmission, and other media apps as
custom resources and let the operator handle deployments, services, storage,
networking, backups, and cross-app integration.

## Supported Applications

| App | Type | Default Port | Tier |
|-----|------|-------------|------|
| Plex | Media server | 32400 | 0 - Media Servers |
| Jellyfin | Media server | 8096 | 0 - Media Servers |
| SshBastion | SSH jump host | 2222 | 0 - Media Servers |
| FileServer | Read-only file sync (rsync, SFTP) | 2222, 2223 | 0 - Media Servers |
| SABnzbd | Usenet client | 8080 | 1 - Download Clients |
| Transmission | BitTorrent client | 9091 | 1 - Download Clients |
| Sonarr | TV management | 8989 | 2 - Media Managers |
| Radarr | Movie management | 7878 | 2 - Media Managers |
| Lidarr | Music management | 8686 | 2 - Media Managers |
| Tautulli | Plex monitoring | 8181 | 3 - Ancillary |
| Seerr | Media requests | 5055 | 3 - Ancillary |
| Maintainerr | Media cleanup | 6246 | 3 - Ancillary |
| Prowlarr | Indexer manager | 9696 | 3 - Ancillary |
| Jackett | Indexer proxy | 9117 | 3 - Ancillary |
| Bazarr | Subtitle management | 6767 | 3 - Ancillary |
| Subgen | AI subtitle generation | 9000 | 3 - Ancillary |
| Unpackerr | Archive extraction | 5656 | 3 - Ancillary |
| Cleanuparr | Download queue cleanup | 11011 | 3 - Ancillary |
| Houndarr | Missing and upgrade search | 8877 | 3 - Ancillary |

## Custom Resources

### ServarrApp

Deploy a single application. The operator creates the Deployment, Service,
PersistentVolumeClaims, ConfigMaps, NetworkPolicies, and Gateway API routes.

```yaml
apiVersion: servarr.dev/v1alpha1
kind: ServarrApp
metadata:
  name: sonarr
spec:
  app: Sonarr
  persistence:
    volumes:
      - name: downloads
        mountPath: /downloads
        size: 50Gi
    nfsMounts:
      - name: media
        server: nas.local
        path: /media
        mountPath: /media
        readOnly: true
```

### MediaStack

Deploy a full media stack with shared defaults and tiered rollout. Apps are
brought up in dependency order: media servers first, then download clients,
then media managers, then ancillary services.

When you remove an app from `spec.apps`, the operator deletes the `ServarrApp` that the stack made for it.
It leaves alone a `ServarrApp` that the stack does not own, even one with the label `servarr.dev/stack`.

```yaml
apiVersion: servarr.dev/v1alpha1
kind: MediaStack
metadata:
  name: media
spec:
  defaults:
    uid: 1000
    gid: 1000
    persistence:
      nfsMounts:
        - name: media
          server: nas.local
          path: /media
          mountPath: /media
          readOnly: true
  apps:
    - app: Jellyfin
      gpu:
        intel: 1
    - app: Transmission
      persistence:
        volumes:
          - name: downloads
            mountPath: /downloads
            size: 100Gi
    - app: Sonarr
    - app: Radarr
    - app: Prowlarr
```

## Features

- **Declarative management** -- define apps as Kubernetes custom resources
- **Tiered rollout** -- MediaStack deploys apps in dependency order
- **Storage** -- PVC volumes and NFS mounts with configurable storage classes
- **Networking** -- Gateway API (HTTPRoute/TCPRoute), TLS via cert-manager, NetworkPolicy generation
- **Backups** -- automated API-driven backups for Servarr v3 apps (Sonarr, Radarr, Lidarr, Prowlarr) with cron scheduling and retention
- **Restore** -- annotation-triggered restore from any backup
- **Cross-app sync** -- Prowlarr automatically discovers and registers Sonarr/Radarr/Lidarr instances
- **Split 4K** -- `split4k: true` on Sonarr/Radarr in a MediaStack automatically creates paired standard and 4K instances
- **Seerr sync** -- Seerr automatically discovers and registers Sonarr/Radarr servers with correct 4K flags
- **Bazarr sync** -- Bazarr automatically discovers and registers Sonarr/Radarr instances for subtitle management
- **Subgen sync** -- Subgen automatically wires up to a Jellyfin instance for Whisper AI subtitle generation
- **Cleanuparr sync** -- Cleanuparr automatically registers the Sonarr, Radarr, and Lidarr instances in its namespace, and optionally Transmission as a download client.
- **Cleanuparr setup** -- With `adminCredentials`, the operator makes the Cleanuparr account and stores its API key. With `appConfig.cleanuparr`, it turns on the queue cleaner, the download cleaner, the orphaned-files scan, and the content blocker, and it sets the cleanup rules with defaults. While the first-run setup is not finished, the operator limits the first-run routes to its own pods with a NetworkPolicy.
- **Download loop detection** -- Sonarr, Radarr, and Lidarr report the items that they download again and again. With `tagDetectedItems`, the operator adds a `looping` tag to the parent entity of each detected item.
- **Houndarr sync** -- Houndarr automatically registers discovered *arr instances, using the admin credentials secret
- **Houndarr setup** -- With `adminCredentials`, the operator makes the Houndarr admin account on first run and logs in to verify it. While the first-run setup is not finished, the operator limits the first-run setup routes to its own pods with a NetworkPolicy.
- **Unpackerr config** -- Unpackerr writes its `unpackerr.conf` from the *arr instances listed in its app config
- **App configuration** -- Transmission settings.json, SABnzbd host whitelist, Prowlarr custom indexers
- **SSH bastion** -- jump host with shell access for the users you list
- **File server** -- read-only rsync and SFTP, with the folders that each user can see ([upgrade from 1.x](docs/upgrade-2.0.md))
- **In-cluster NFS** -- MediaStack can deploy its own NFS server and auto-inject media mounts, or point at an external NAS
- **GPU passthrough** -- NVIDIA, Intel, and AMD device support for hardware transcoding
- **Admin credentials** -- declarative admin accounts via referenced Secrets, with automatic rotation
- **Validating webhook** -- admission validation of ServarrApp specs (port ranges, resource limits, unique names, immutable fields) and of MediaStack quantities and storage paths
- **Drift detection** -- continuously reconciles live Deployment drift back to the desired spec
- **Observability** -- Prometheus metrics and structured JSON logging

## Quick Start

### Prerequisites

- Kubernetes 1.27+
- Helm 3
- cert-manager (optional, for webhook TLS and app TLS certificates)

### Install

```bash
kubectl create namespace servarr

# Install CRDs (requires cluster-admin)
helm install servarr-crds \
  oci://ghcr.io/phaedrus1992/servarr/servarr-crds

# Install operator
helm install servarr-operator \
  oci://ghcr.io/phaedrus1992/servarr/servarr-operator \
  --namespace servarr
```

To watch all namespaces (requires cluster-admin for the operator):

```bash
helm install servarr-operator \
  oci://ghcr.io/phaedrus1992/servarr/servarr-operator \
  --namespace servarr \
  --set watchAllNamespaces=true
```

### Deploy an app

```bash
kubectl apply -f - <<EOF
apiVersion: servarr.dev/v1alpha1
kind: ServarrApp
metadata:
  name: sonarr
spec:
  app: Sonarr
EOF
```

### Verify

```bash
kubectl get servarrapp
kubectl get pods
```

## Documentation

- [Installation](docs/installation.md) -- prerequisites, Helm values, upgrade, and uninstall
- [Upgrading from 1.2.x to 1.3.x](docs/upgrade-1.3.md) -- version-specific migration steps
- [Configuration](docs/configuration.md) -- full CRD field reference
- [Examples](docs/examples.md) -- working YAML for every app type
- [Networking](docs/networking.md) -- services, Gateway API, TLS, and NetworkPolicy
- [NFS Volumes](docs/nfs-volumes.md) -- in-cluster NFS server and automatic media mounts
- [GPU Scheduling](docs/gpu-scheduling.md) -- GPU-aware scheduling with Node Feature Discovery
- [Hardware Transcoding](docs/nfd-gpu-transcoding.md) -- enabling GPU transcoding for Jellyfin and Plex
- [Backup and Restore](docs/backup-restore.md) -- API-driven and volume-level backups
- [Admin Credentials](docs/admin-credentials.md) -- declarative admin account management
- [Image Verification](docs/image-verification.md) -- verify the signature, SBOM, and provenance of a published image, and the chart signatures
- [Troubleshooting](docs/troubleshooting.md) -- common issues and diagnosis
- [Contributing](docs/contributing.md) -- development setup and CI commit message flags

## Architecture

The operator is written in Rust and organized as a Cargo workspace:

| Crate | Purpose |
|-------|---------|
| `servarr-crds` | CRD definitions (ServarrApp, MediaStack) |
| `servarr-resources` | Kubernetes resource builders (Deployment, Service, PVC, etc.) |
| `servarr-api` | REST API clients for managed applications |
| `servarr-operator` | Reconciliation controllers, webhook, metrics server |

## License

MIT
