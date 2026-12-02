# Design: Sportarr application support

Issue: [#842](https://github.com/phaedrus1992/servarr-operator/issues/842) · v1.5.0

## Runtime contract

Add `AppType::Sportarr` with wire value `Sportarr`, canonical slug `sportarr`, and deployment-order classification alongside Sonarr. [Sportarr's official install](https://sportarr.net/) specifies image repository `sportarr/sportarr`, port 1867, writable `/config` and `/data`, and PUID/PGID/TZ. Choose an immutable tested release/digest during image integration; include supported manifest platforms in the change evidence. Never infer that all tags support arm64 from the existence of native ARM builds.

Use the existing LinuxServer-style PUID/PGID security path only after the pinned image has passed the same user-switching fixture; upstream env names alone do not prove entrypoint compatibility. Expose a ClusterIP Service on 1867. Gateway remains opt-in and should not expose an unconfigured admin UI by default. Use a TCP liveness/readiness probe on 1867 initially, supported by the existing typed ProbeSpec; do not invent an HTTP health route. This proves process availability, not authenticated API health.

Persist config in the normal config PVC. `/data` is a user-supplied common media/downloads PVC or NFS export, mounted once so subdirectories can hardlink. Do not create disconnected download and library PVCs while promising hardlinks. The library and download directory names are user choices within `/data`; no automatic TV/movie NFS mapping is added for sports. Preserve existing mounts for other app types. Examples must show a valid existing claim or explicit NFS volume and explain the required directory layout.

## Operator surface

Update `spec.rs` (ALL/as_str/tier/schema), `image-defaults.toml`, `defaults.rs`, media/resource mount mapping, generated CRDs, README supported-app table, `docs/examples/sportarr.yaml`, and smoke manifests. Test every exhaustive match affected by the new variant. No empty AppConfig variant is needed merely to add the app; generic env/image/storage fields cover this version.

Sportarr API automation is outside this initial deployment contract. Do not enable backup, API health, Prowlarr registration, credentials injection, or cross-app sync by mapping Sportarr to Sonarr without a verified API contract. Requests for unsupported capabilities receive the same explicit rejection/unsupported handling as other non-arr-API apps; they must not silently claim successful synchronization.

## Acceptance

A fresh `spec.app: Sportarr` renders valid resources with persistent config and port 1867. The pinned image starts under the intended security profile, serves the UI, survives restart without state loss, and can import a test release between directories on `/data`. A read-only data mount must not be used for an importing manager. Test explicit image override, existing claim, UID/GID, service override, and omission of a Gateway. CRD/example CI uses the actual `spec.app` field. No fake API key or assumed Sonarr endpoint is generated.

[Upstream troubleshooting](https://wiki.sportarr.net/troubleshooting/) explains shared-filesystem hardlinks and download path matching; preserve that constraint in the example.
