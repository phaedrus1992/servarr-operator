# Design: ErsatzTV application support

Issue: [#385](https://github.com/phaedrus1992/servarr-operator/issues/385) · v1.5.0

## Runtime and scope

Add `AppType::ErsatzTV` (wire value `ErsatzTV`, slug `ersatztv`) as a streaming application, with a deployment-order classification alongside Jellyfin/Plex. This version targets the legacy distribution documented by [ErsatzTV Docker installation](https://ersatztv.org/docs/installation/docker/): `ghcr.io/ersatztv/legacy`, port 8409, writable persistent `/config`, read-only media mounts. Do not silently switch to the separate Next image. Pin a tested release/digest and record supported platforms/security behavior during image validation.

Use the existing generic resource model, with a config PVC and ClusterIP Service. Configure channel creation and schedules in the UI; API-driven channel management and API-key provisioning are not part of this issue. TCP liveness/readiness on 8409 is the initial availability contract, avoiding an unverified HTTP health path. Do not claim TCP success proves channel playback or authenticated health.

## Storage and security

MediaStack auto-wiring mounts supported TV/movie/music libraries read-only, preserving the existing library names and paths; standalone examples use explicit read-only mounts. Keep `/config` writable across restart. Render a disk-backed emptyDir named `transcode` at `/transcode` with `sizeLimit: 1Gi` in the app-specific volume builder. Add that path/name to the reserved-volume contracts so user mounts cannot shadow it. This initial release does not expose a memory-backed mode: the current generic persistence schema does not model emptyDir medium/size, and the old draft incorrectly assumed it did. Exhausting scratch space must fail the playback check visibly; document the 1Gi initial limit and leave configurable scratch sizing to a typed follow-up. An unbounded tmpfs must not be introduced.

The container security profile must be validated against the pinned image, including actual UID/GID behavior; do not assume PUID/PGID from unrelated images. GPU support is opt-in through existing GPU resource/selector machinery after a real playback test. Do not add privileged containers or host networking by default.

Port 8409 serves management and streams by default. [Upstream networking](https://ersatztv.org/docs/networking/) supports separate ports and optional OIDC/JWT, but initial operator deployment leaves Gateway disabled unless explicitly requested. Examples for public access must explain management authentication; never auto-publish an unauthenticated management UI. Secrets for optional auth use existing Secret references, never literal credentials in example YAML or generated status.

## Files and contracts

Update `AppType::ALL`, display/slug/tier/schema in `spec.rs`, `image-defaults.toml`, defaults/config mount selection, media mapping, generated CRDs, README, a `docs/examples/ersatztv.yaml`, and a smoke manifest. No app-specific config variant is needed for an empty UI-managed settings surface. Explicit image/storage/probe overrides keep working. API health, backup and arr-sync capabilities must be explicitly unsupported until implemented, rather than reusing a different app adapter.

## Acceptance

Test new variant serde/schema/defaults; config mount persistence; read-only media; bounded disk-backed transcode storage; no default public route; and explicit image/service/security overrides. The pinned-image smoke fixture serves the UI and plays a short test channel; restarting preserves channel settings. Confirm a media write fails while transcoding can write only to its configured scratch path. Document that restoring a backup is the supported downgrade path for database migrations, rather than assuming old images can read new databases.
