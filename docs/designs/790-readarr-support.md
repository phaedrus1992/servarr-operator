# Design: Readarr support — deferred

Issue: [#790](https://github.com/phaedrus1992/servarr-operator/issues/790) · v1.5.0

## Decision: deferred on 2026-12-02

The user deferred Readarr support pending selection of a maintained replacement. [Readarr's official repository](https://github.com/Readarr/Readarr) is archived and announces retirement because its metadata service is unusable. A deployable image is not sufficient to promise a usable book manager. Do not implement or ship this feature while deferred. Resuming requires an explicit decision to reopen the work and select a distribution with a working metadata provider.

## Retained requirements for future reconsideration

The following requirements are reference material for a future design revision, not active implementation scope.

Add `AppType::Readarr`, wire value `Readarr`, canonical slug `readarr`, AppType::ALL/schema/display/default coverage, and an explicit deployment-order classification alongside Lidarr. Extend image defaults only after the chosen distribution's image, version, supported architectures, security model, port, config mount and health route are validated. Use `spec.app`, not `spec.appType`, in examples.

Reuse generic Service, Deployment and config PVC rendering. Book storage is writable for import; do not map books onto `/music` or `/tv`. Add an explicit optional book path to the MediaStack NFS mapping only if the chosen contract uses it; omission must not create a new library or mutate existing mounts. Downloads and book libraries should share a common filesystem for atomic moves/hardlinks where supported. Document existing-claim and backup/restore behavior.

Use `spec.apiKeySecret` with `api-key` data, and the app's verified API-key injection mechanism. Health requests must use the correct versioned API; do not route Readarr through Sonarr v3 models based on family resemblance. Add a dedicated adapter if model contracts differ. Unsupported backup or update API capabilities return an explicit unsupported condition rather than fabricated success.

Companion capabilities are per consumer: Houndarr and Cleanuparr may register Readarr only after pinned integration fixtures succeed; Unpackerr already has a typed Readarr target and needs an actual reachable app/key. Do not add Readarr to a global Sonarr/Radarr list that would send it to unsupported Maintainerr or Seerr routes.

## Requirements before resuming implementation

After the owner chooses upstream, replace this section with a concrete compatibility table: source repository and immutable image, listen port, persistence paths, UID/GID behavior, readiness endpoint, API base path, auth environment variables, supported health/backup/sync operations, metadata endpoint and its operator/user ownership. Include upstream citations and one boot/import test. An implementer must not fill these from guesses.

## Acceptance

Default/schema/example checks include the new variant, deployment survives restart, supplied API key authenticates, a real book can be discovered through the selected metadata provider and imported into the mounted library, and supported companion registrations succeed without duplicates. Negative tests cover invalid key, unavailable metadata provider, unsupported companion, and missing library mounts. User-facing docs must identify distribution and maintenance status; automated dependency updates must not cross distributions.
