# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [2.0.1](https://github.com/phaedrus1992/servarr-operator/compare/v2.0.0...v2.0.1) (2027-01-01)


### Image Updates

* update Bazarr 1.6.1 to 1.6.3 ([7309950](https://github.com/phaedrus1992/servarr-operator/commit/73099502df96cac86eca71f21c31449d15c277d2))
* update Cleanuparr 2.11.3 to 2.11.5 ([7309950](https://github.com/phaedrus1992/servarr-operator/commit/73099502df96cac86eca71f21c31449d15c277d2))
* update Jackett 0.25.112 to 0.25.204 ([7309950](https://github.com/phaedrus1992/servarr-operator/commit/73099502df96cac86eca71f21c31449d15c277d2))
* update Prowlarr 2.7.0 to 3.1.0, a major release on .NET 10 ([7309950](https://github.com/phaedrus1992/servarr-operator/commit/73099502df96cac86eca71f21c31449d15c277d2))
* update Radarr 6.4.4 to 7.0.3, a major release on .NET 10 ([7309950](https://github.com/phaedrus1992/servarr-operator/commit/73099502df96cac86eca71f21c31449d15c277d2))
* update SABnzbd 5.1.2 to 5.1.3 ([7309950](https://github.com/phaedrus1992/servarr-operator/commit/73099502df96cac86eca71f21c31449d15c277d2))
* update Subgen 2026.12.5 to 2026.12.14 ([7309950](https://github.com/phaedrus1992/servarr-operator/commit/73099502df96cac86eca71f21c31449d15c277d2))
* update Transmission 4.1.3 to 4.1.4 ([7309950](https://github.com/phaedrus1992/servarr-operator/commit/73099502df96cac86eca71f21c31449d15c277d2))
* update Unpackerr 0.16.1 to v1.1.1, a major release with named keys and a web UI on port 5656 ([7309950](https://github.com/phaedrus1992/servarr-operator/commit/73099502df96cac86eca71f21c31449d15c277d2))


### Fixed

* **crds:** install the CRDs on Kubernetes 1.37 ([bcfbc47](https://github.com/phaedrus1992/servarr-operator/commit/bcfbc4771395a53323a3f39a2fa4340567e00d71))
* **crds:** install the CRDs on Kubernetes 1.37 ([86b0317](https://github.com/phaedrus1992/servarr-operator/commit/86b0317b82b85edcc7d58b51cf1eca468c725ba5)), refs [#1207](https://github.com/phaedrus1992/servarr-operator/issues/1207)
* FileServer host key mode, stack cleanup, and stale user keys ([53c47b8](https://github.com/phaedrus1992/servarr-operator/commit/53c47b88eee4a5e0f999b6a220cc3fc4fda94d43))
* **mediastack:** keep an app that the stack does not own ([cdc6341](https://github.com/phaedrus1992/servarr-operator/commit/cdc634173cee7a0a612be8382e2873856234be87))
* **resources:** set sshd host keys to 0600 at every start ([0c61eeb](https://github.com/phaedrus1992/servarr-operator/commit/0c61eeb3496a74ff163b3964dea8d5e68c236255))
* **resources:** skip the host key step when host-keys is removed ([aa14afa](https://github.com/phaedrus1992/servarr-operator/commit/aa14afaf00e37a5097124270ec50e8d3d914fd84))
* **secrets:** refuse a key Secret that a person made ([4a2d408](https://github.com/phaedrus1992/servarr-operator/commit/4a2d40892cde2662959615edfa9e2dfc8709d371))
* **secrets:** remove the key of a removed user from the key Secret ([1a8357b](https://github.com/phaedrus1992/servarr-operator/commit/1a8357bc118cca99c85505d0afced5b7d37840f2))
* **secrets:** trust the operator labels only on an unowned Secret ([acf7e05](https://github.com/phaedrus1992/servarr-operator/commit/acf7e05b85c0cde2171e139497ab9f7247fdcb1b))
* **status:** keep a refused spec unobserved and not Ready ([65a0806](https://github.com/phaedrus1992/servarr-operator/commit/65a0806e61948f2faf0375cc91892aaffb4ac8d6))
* **status:** name a refused Secret in a status condition ([0b132c0](https://github.com/phaedrus1992/servarr-operator/commit/0b132c0b6a71904ffb9a9f390465e689e66bc9ef))
* **transmission:** apply RPC authentication before the daemon starts ([7309950](https://github.com/phaedrus1992/servarr-operator/commit/73099502df96cac86eca71f21c31449d15c277d2))
* **transmission:** probe over TCP when the app has no admin credentials ([7309950](https://github.com/phaedrus1992/servarr-operator/commit/73099502df96cac86eca71f21c31449d15c277d2))
* **transmission:** replace the pod on update when the app has a config volume ([7309950](https://github.com/phaedrus1992/servarr-operator/commit/73099502df96cac86eca71f21c31449d15c277d2))


### Changed

* **transmission:** write settings.json with mode 0644 in place of 0660, so each user of the volume can read the RPC password hash ([7309950](https://github.com/phaedrus1992/servarr-operator/commit/73099502df96cac86eca71f21c31449d15c277d2))


### Dependencies

* configure release-please in place of cargo-release ([7309950](https://github.com/phaedrus1992/servarr-operator/commit/73099502df96cac86eca71f21c31449d15c277d2)), refs [#1194](https://github.com/phaedrus1992/servarr-operator/issues/1194)
* **renovate:** mark image updates for the changelog ([9259a69](https://github.com/phaedrus1992/servarr-operator/commit/9259a69939863cd369a46c13fabe663c05012d54)), refs [#1194](https://github.com/phaedrus1992/servarr-operator/issues/1194)

## [2.0.0] - 2026-12-28

**Security note:** releases 1.0.0 to 1.4.1 have holes in the SSH bastion `rsync` and `restricted-rsync` users and in the NFS server paths. A bastion user could change and delete files, and anyone who can edit a `MediaStack` with an NFS server could run commands as root. Upgrade to this release. The Security and Fixed sections below have the details and what changes for existing users.

### Image Updates

- **Jackett**: `0.24.2486` -> `0.25.112`
  - The 0.25 series opens at v0.25.8 with a bump to .NET 10, and cardigann definitions gain multiple-category support
  - The rest of the range is indexer-definition rollups (domain changes, tracker additions and removals). Nothing in the range is a breaking change that users must act on
- **Maintainerr**: `3.26.0` -> `3.34.0`
  - 3.34.0 is breaking: `POST`/`PUT /api/rules` and `/api/collections` now reject actions the target *arr cannot perform. New Remaining disk space (%) rule for Radarr and Sonarr. PGP-encrypted email is fixed with no unencrypted fallback
  - 3.31.0 is a security update: the image is rebuilt on Node 26.12.1 to distrust the compromised eMudhra CAs. Seerr watchlist rules are added
  - 3.30.0 adds Ombi as a request service alongside Seerr, and moves service settings into a Services section
  - 3.29.0 adds a targeted media-server folder rescan right after an *arr delete, and collection size calculations now do one sweep per collection instead of one per removed item
  - 3.28.0 supports Transmission as a download client for job cleanup, and fixes the qBittorrent seeding-time unit comparison
- **SABnzbd**: `5.1.1` -> `5.1.2`
- **Prowlarr**: `2.5.2` -> `2.7.0`
  - 2.7.0 makes wildcard IP addresses work in Allowed Hosts, adds a `base64decode` filter to cardigann definitions, and bumps the indexer definition to v12
  - 2.6.0 fixes HTTP Basic auth credentials with non-ASCII characters, and fixes a null-reference crash when download-client requests omit categories
- **Seerr**: `v3.4.1` -> `v3.5.2`
  - Breaking (API only): `GET /settings/plex/library` and `/settings/jellyfin/library` no longer accept `sync`/`enable` query params, and reading no longer toggles the enabled state. Sync is now `POST .../library/sync`, and toggling is `PUT .../library/{libraryId}`. The web UI already uses the new endpoints, so only direct API consumers are affected
  - Security: patches two GHSA advisories. Notification credentials of other users leaked via request detail endpoints, and unfiltered user objects (email, plexId, permissions) leaked via `mediaInfo` on `/movie/:id` and `/tv/:id`
  - New: override rules apply to advanced requests, hide already-requested media, demo mode, ntfy.sh tags and Gotify poster embed for notifications, user search by username or email, and custom Plex metadata-provider GUID scheme support in the scanner
  - Many request-handling fixes: quota is enforced when editing a request, editing no longer re-requests covered seasons or steals another request's season, requests for the same title are serialized, and seasons with no episodes are skipped when requesting all seasons
- **Bazarr**: `1.6.0` -> `1.6.1`
- **Cleanuparr**: `2.10.5` -> `2.11.3`
  - Breaking: Seeker cycle tracking is improved, and an episode search mode is added for proactive searches
  - Seeker gains tags, quiet hours, snooze after unsuccessful searches, an eligibility preview, a cycle reset button, completion notifications, a custom-format gap selection strategy, and a Radarr availability option
  - Proactive search now supports Lidarr, Whisparr v2/v3, and Sportarr. Chaptarr support is added, and the local blocklist reloads on change
  - Download-client fixes relevant to a Transmission setup: paused rTorrent downloads are no longer struck as stalled, paused uTorrent downloads no longer read as downloading, stopped rTorrent/uTorrent torrents are now included by the Download Cleaner, and v2.11.3 fixes Transmission float limits
- **Houndarr**: `v1.13.2` -> `v1.14.0`
  - New `HOUNDARR_URL_BASE` (Helm `env.urlBase`) serves Houndarr under a sub-path such as `/houndarr`
  - New per-pass Missing Tag Exclude, Cutoff Tag Exclude, and Upgrade Tag Exclude settings (schema v22, empty by default)
  - Schema v23 caps instance number settings and resets out-of-range values to defaults once at startup with a WARNING log. To roll back schemas v22/v23, downgrade to 1.13.4, which runs on a v23 database
  - A failed `/tag` lookup now skips tag-filtered passes for that cycle instead of searching them unfiltered. Cutoff searches on Sonarr, Lidarr, Readarr, and Whisparr v2 in Chronological order now go oldest-first
  - Cooldowns are kept when wanted lists are incomplete or change mid-read. Upgrade-only instances now report real failures instead of "nothing to upgrade right now"
  - Masterkey handling is hardened: a damaged `houndarr.masterkey` stops startup with exit code 1 and is never replaced
- **Plex**: `1.43.3` -> `1.43.5`
- **Radarr**: `6.3.0` -> `6.4.4`
  - 6.4.0 is a fix-focused minor: Trakt import no longer crashes on watchlist entries with a null TMDB ID, source/modifier/resolution specifications are now validated, streaming extensions are excluded when probing media info, and bulk UpdateMany/SetFields are wrapped in a transaction
  - The 6.4.x line adds a Trusted Networks setting, hostname validation, and a "filter movies by movie file quality" option, and fixes connecting to Jellyfin 12+
- **Tautulli**: `2.18.1` -> `2.19.1`
  - 2.19.0 is a large security release: minimum Python is now 3.11, and Docker and packages move to Python 3.14
  - Installs with no password set generate a temporary random password on upgrade. The login info is in the Tautulli log file, so change it after logging in
  - Non-local clients are refused when no password is set. Opt out with `allow_public_no_password = 1` in the config
  - Security fixes: SSRF in `/pms_image_proxy`, CSRF via state-changing GET endpoints, a GIT_PATH command injection, and three XSS fixes
  - Removed: OneSignal notifications for the Tautulli Remote app, PlexWatch and Plexivity importers, the `/delete_duplicate_libraries` endpoint, and the arm/v6 Docker image
- **Subgen**: `2026.07.3` -> `2026.12.5`
  - November 2026: Subgen switched from faster-whisper to whisper.cpp in every image (NVIDIA CUDA, Intel/AMD GPUs including integrated via Vulkan, and CPU, on amd64 and arm64), plus a new Jetson image. On NVIDIA it is about 1.35x faster than faster-whisper int8 at the same accuracy with less VRAM
  - Behavior changes in that switch: models download again on first start, `:amd` now points to the Vulkan image (the ROCm image is retired), images no longer include faster-whisper, and the old stable-ts version is preserved unsupported on the `legacy-stable-ts` branch
  - New settings: `HALLUCINATION_FILTER` (on by default) removes looped phrases and invented credits, `DETECT_LANGUAGE_OFFSET` skips the first 90 seconds for language detection, and `WHISPER_THREADS` auto-sizes for whisper.cpp. Queued files survive a restart (`QUEUE_FILE`)
  - Subgen publishes no GitHub releases or tags, so these highlights come from the dated "Updates" section in the README, not from release notes

### Added

- Keep a second copy of the Cleanuparr rule record in `status.cleanuparrRuleRecord`. When the `<app>-rule-ids` ConfigMap is deleted, the operator makes it again, and still knows which rules it made. Upgrade `servarr-crds` before the operator (#1104).
- Sign both published Helm charts with cosign keyless signing. See `docs/image-verification.md` to verify a chart (#1114).
- Add the `FileServer` app: read-only `rsync` and SFTP, where each user sees only the folders listed for that user. It runs its own image, `servarr-file-server` (#1060).
- Add `appConfig.cleanuparr`. The operator turns on the queue cleaner, the download cleaner, the orphaned-files scan, and the content blocker of Cleanuparr, and sets the blocklist. An absent object leaves the settings alone. The operator writes nothing while another cleanup is active, such as an unsuspended `download-cleanup` CronJob. The `CleanuparrConfigReady` condition reports the result. Upgrade both charts with the operator, because it needs read access to CronJobs (#792).
- Add Cleanuparr cleanup rules to `appConfig.cleanuparr`: failed-import and metadata strikes, stall and slow rules, seeding rules, dead-torrent and unlinked settings, and the strikes of each *arr app. The defaults add one stall rule and one slow rule. The operator records the rules that it makes, and turns a rule off when it leaves the spec. It reports a rule of yours with the same name and does not change it, and it never deletes a rule (#971, #979).
- Set up the Cleanuparr account and its API key. With `adminCredentials` and `apiKeySecret` on a Cleanuparr app, the operator makes the account on first run, reads the key from Cleanuparr, and stores it in the Secret. The new `BootstrapReady` condition reports the result. Sync waits for it, and so does the Gateway route (#785).
- Set up the Houndarr admin account. With `adminCredentials` on a Houndarr app, the operator makes the account on first run and logs in to verify it. The `BootstrapReady` condition reports the result. Sync waits for it, and so does the Gateway route (#786).
- Publish a `FirstRunRoutesOpen` Warning Event when a Cleanuparr or Houndarr app with `adminCredentials` has no verified login and no NetworkPolicy restriction applies (#1000).
- Report in the new `RpcAuthEnforced` condition whether Transmission asks for the credentials when `adminCredentials` is set (#942).
- Add `downloadLoopDetection` for Sonarr, Radarr, and Lidarr. It reports items that are downloaded again and again in a ConfigMap, two conditions, Events, and a metric. Upgrade both charts with the operator (#841).
- Add `tagDetectedItems` to `downloadLoopDetection`. When `true`, the operator adds a `looping` tag to the parent entity of each detected item. Sonarr tags the series, Radarr the movie, and Lidarr the artist. The operator keeps every existing tag and never removes one. A tag write failure is visible and does not remove the detection result (#933).
- Report the health errors and warnings of Sonarr, Radarr, Lidarr, and Prowlarr in `AppHealthy` and `status.healthWarningCount`. Count the download queue in the `servarr_operator_queue_items` metric and report the `QueueObserved` condition (#835).
- Add `cleanuparrSync.downloadClients`, which registers Transmission apps as Cleanuparr download clients. It is off by default (#793).
- Add `houndarrSync.searchDefaults` for the search modes of new Houndarr instances (#794).
- Add `batchSize`, `hourlyCap`, and `sonarrSearchMode` to `houndarrSync.searchDefaults`. An unset field keeps the Houndarr default. Upgrade the `servarr-crds` chart to use them (#921).
- Register Lidarr instances in Cleanuparr. Cleanuparr could not see failed Lidarr imports, because the operator registered only Sonarr and Radarr (#789).
- Report `Degraded` with reason `BlocklistBlocksPeers` when a Transmission app has a peer blocklist and a TCPRoute exposes its peer port. The operator now needs `list` on `tcproutes`, so upgrade the chart with the operator (#873).
- Add a troubleshooting section for stuck download queues. It covers the `DownloadDataHealthy` reasons and the Transmission self-heal settings (#837).
- Add `defaultConfigStorageClass` and the `PvcVolume.allowClusterDefault` field. A protected config claim for Cleanuparr, Houndarr or Unpackerr now resolves its StorageClass explicitly, and the ServarrApp reports a `ConfigStorageReady` condition when it cannot (#820).
- Add `houndarrSync.adoptExistingRegistrations` and the `ExistingRegistrationUnmanaged` condition. The operator keeps a mapping from the source app UID to the Houndarr instance ID, and applies `searchDefaults` to instances that it already manages. When `adoptExistingRegistrations` is `true`, the operator adopts instances that exist by name only, after checking that the name, kind, and URL match (#924).

### Changed

- **Breaking:** keep the Transmission RPC IP whitelist on for an app with no credentials. The operator sets it through the `WHITELIST` environment variable of the image. Clients outside `10.*`, `172.*`, and `192.168.*` are now refused, such as pods on an IPv6 network. Set `adminCredentials`, or set `WHITELIST` in `env` (#891).
- **Breaking:** require consent for a sync into another namespace. When `namespaceScope` names another namespace, annotate that namespace with `servarr.dev/allow-sync-from: <namespace of the app>`, or the sync stops with `NamespaceNotAllowed` and a delete of an app does not reach that instance. The operator now needs `get` on `namespaces`, so upgrade the chart with the operator (#1148).
- Stop making a random API key Secret for a Cleanuparr app that sets `adminCredentials`. Cleanuparr rejects such a key, so the operator now stores the key that Cleanuparr gives. An app with no `adminCredentials` keeps the old behavior (#785).
- Read the Houndarr admin credentials from the generic `adminCredentials.secretName`. The `houndarrSync.adminCredentialsSecret` field stays as a legacy fallback. The webhook rejects a spec that sets both to different Secrets (#786).
- **Action needed for an Overseerr volume.** The Seerr ownership migration is now off by default. It runs a root init container, which restricted Pod Security rejects. If the config volume still belongs to the Overseerr user, upgrade the `servarr-crds` chart, set `appConfig.seerr.migrateConfigOwnership: true`, then upgrade the operator (#547).
- Refuse to create a protected config claim from the cluster default. An NFS-backed claim breaks SQLite locking, so the claim is created only from an explicit class, the operator default, or `allowClusterDefault: true` (#820).
- Publish a `ConfigStorageMigrationAdvisory` Warning Event and report `ConfigStorageReady=False` with reason `StorageClassMigrationRequired` when an existing protected claim sits on a different StorageClass. The claim is never deleted or recreated (#820).
- Report the config volume as healthy when its claim already exists but the operator now resolves no StorageClass for it, so removing `defaultConfigStorageClass` does not turn a working app red (#820).

### Removed

- **Breaking:** remove the `sftp`, `scp`, `rsync`, and `restricted-rsync` users of the SSH bastion. It is now only a jump host, and a stored user with one of these modes gets no account. Move such users to a `FileServer`; see `docs/upgrade-2.0.md` (#1060).
- **Breaking:** remove `tcpForwarding`, `disableSftp`, and `sftpChroot`, and ignore `restrictedRsync`. TCP forwarding is now always on for jump host users, also with a stored `tcpForwarding: false`.
- The bastion no longer gets NFS mounts from a `MediaStack`, or NFS egress rules.

### Security

- Accept a cosign signature only from the refs that sign a release: a `v*` tag for the images and charts, and `main` or a release branch for the file server image (#1128).
- A public key that you remove from a user now also leaves the `authorized-keys` Secret. Releases before 2.0.0 kept it, so the SSH bastion still accepted the key (#1060).
- Close the holes of the SSH bastion file users. An `rsync` login could change files or skip its limit, and the `sftp` and `scp` modes gave a normal shell. Those modes are gone, and the file server limits each user with read-only mounts and `sshd` settings (#1060).



- Stop an API key from reaching another host through a redirect. The API-key and Transmission clients follow only a 307 or 308 with the same scheme, host, and port, as a URL Base causes. The Houndarr and Cleanuparr clients follow none (#1022).

- Limit the Cleanuparr first-run routes to the operator pods with a NetworkPolicy until the first login works, as the `AdminAccountVerified` condition records. The first-run routes need no login, so any pod that can reach the Service could create the first account before the operator does. The chart sets the `OPERATOR_NAMESPACE` env var that the NetworkPolicy needs. A cluster that does not enforce NetworkPolicy leaves the routes open (#973).

- Limit the Houndarr first-run setup routes to the operator pods with the same NetworkPolicy while `BootstrapReady` is not `True` (#786).

- Upgrade `serde_json` to 1.0.157 to close RUSTSEC-2026-0649, RUSTSEC-2026-0650, and RUSTSEC-2026-0659.

- Upgrade the pinned tokio and url crates to patched releases, and ignore two new advisories that this build cannot reach: kube's unused `openssl-tls` connector, and chrono reached through kube-client (#877).

- Keep the Transmission credential value out of the init script's process arguments, read it with `jq --rawfile`, and make the temporary merge files owner-only and always-removed. Both Transmission init scripts do this, and a partial credential mount now fails the container instead of serving RPC without authentication (#848).

- Sign every published image with cosign keyless signing, and attach an SBOM and a build provenance attestation to it. A verify step fails the release when the signature does not check out. Two Trivy scans watch the image: a pull request builds it and fails on a fixable HIGH or CRITICAL CVE, and a weekly workflow scans the published image. See `docs/image-verification.md` to verify an image yourself (#955).

### Fixed

- Replace the pod on update when the app has a config volume. Two pods no longer write one database at the same time, which crashed a new Sonarr pod. An update now has a short break (#1167).
- Say in the `ApiKeyRejected` message that a line break at the end of `api-key` causes it (#1175).
- Escape the API keys and URLs that Unpackerr gets, so that a quote or a backslash no longer makes `unpackerr.conf` invalid. A file that is already there stays as it is. Delete `/config/unpackerr.conf` to have a broken one written again (#1165).
- Send Prowlarr the address of its own Service when the operator registers an app. The sync could not register any app, because Prowlarr sent `localhost:9696` to Sonarr, Radarr and Lidarr (#1178).
- Stop the warning at startup that called the `mediastacks` CRD stale when it was current.
- Set the admin login of Prowlarr and Lidarr. The operator called an API that they don't have, so both ran with no login (#1181).
- Reach the API of Seerr. The Seerr sync never worked, and with it on, the delete of a Sonarr or Radarr never finished (#1182).
- Update a Sonarr or Radarr that Seerr already has. Seerr refused each update with HTTP 400 (#1182).
- Report `NotSupported` for `adminCredentials` on Seerr. The operator sets no Seerr login, and a stack default no longer reaches Seerr. Finish the setup of Seerr in its web page (#1183).
- Keep what a user set in Seerr. An update changes only the fields of the operator, and the profile and folder only when `appConfig` gives them (#1182).
- Remove a deleted app from Cleanuparr, Houndarr and Maintainerr. Turn it off with `autoRemove: false` in the sync block (#1185).
- Name each Seerr server with no profile or folder in the `SeerrSyncReady` message (#1187).
- Keep the tags and the sync level of a Prowlarr application on an update (#1188).
- Stop making a random API key Secret for Cleanuparr, which makes its own (#1189).
- Keep a Bazarr link whose host is not a Service of the synced namespace (#1190).
- Keep the Prowlarr applications that a user added. `autoRemove` removes only one whose host is a Service of the synced namespace (#1186).
- Leave the Seerr default flag to the user, and give it to no second instance.
- Keep the Seerr servers that a user added. `autoRemove` removes only a server whose host is a Service of the synced namespace (#1182).
- Stop making a random API key Secret for Maintainerr, which never got the key (#1184).
- Stop making a random API key Secret for Seerr, which Seerr refused. If you have one, put the key from Settings > General of Seerr into it. Until then, the delete of a Sonarr or Radarr waits (#1182).
- Run the Maintainerr sync without an `apiKeySecret`. It waited for a Secret that nothing made (#1184).
- Stop the Seerr ownership migration also for an existing claim or an NFS mount at `/app/config` under another volume name.
- Add the Service names of SABnzbd to `host_whitelist`, so that SABnzbd accepts the calls of the operator. It answered 403 to each call. Names that you added stay, and a password with `&` or `#` now arrives whole (#1172).
- Set up the Jellyfin admin account without an error on each later pass. A login that works is not changed. A new password is set with the old one, which the operator keeps in a `<app>-applied-admin` Secret (#1174).
- Set the Tautulli admin login. The operator called a command that Tautulli does not have, and got 401. An init container now writes the login into `config.ini`, and the operator checks it. An app with nothing mounted at `/config` gets an empty volume there, so that the login or the API key still reaches it (#1173).
- Set the Bazarr admin password so that it opens the form login. The operator sent the MD5 of the password, which Bazarr hashed again. The operator now refuses the values that Bazarr changes before it stores them: `true`, `false`, `None`, `null`, `undefined`, and a user name such as `007` or `1_000`. It also logs in after the write, and reports a refused login (#1159, #1162, #1163).
- Accept a Bazarr API key of visible ASCII characters with no space, such as a base64 key that you made yourself. Another key stops the pod with a message that names the Secret. The operator and the Bazarr pod drop a line break at the end of an `api-key` value. Sonarr, Radarr, Lidarr and Prowlarr read the Secret themselves, so their `api-key` must hold no line break (#1164).
- Fix SFTP on the file server on a node with a high open-file limit. The session used a full CPU and the client was disconnected. The image is now `1.10.0-r2` (#1155).
- Set the Bazarr API key where Bazarr reads it, `auth.apikey`. Each call of the operator got HTTP 401, so Bazarr sync and the Bazarr admin credentials did not work. The Bazarr pod restarts at the upgrade, and an existing `config.yaml` gets the key (#1152).
- Admit the operator pod in the NetworkPolicy of each app. A cluster-wide operator timed out on each API call where the network plugin enforces policy (#1150).
- Keep the `lastTransitionTime` of a condition while its status does not change, except where it is the time of the last check. A new time on each pass restarted the reconcile at once, about once each second for an app that could not be reached (#1151).
- Accept a partial `resources` block. Each empty value takes the value of the next layer: `split4kOverrides`, app, `MediaStack` defaults, built-in default. Before, the API server refused the Deployment (#1087).
- A failed read of the Deployment now says so in the `Ready` condition, not only that no replica is ready.
- The CRD drift hook now fails when `git status` fails.
- A variable of `spec.env` with the name of an operator credential variable no longer gives two variables of that name, which the API server refused.
- A Sonarr or Radarr in deletion is no longer the primary of its kind for the Bazarr sync.
- A deleted app now gets a `CleanupSkipped` Warning Event when its registration can stay in Prowlarr or Seerr.
- A failed delete of the in-cluster NFS server now fails the MediaStack reconcile instead of only a log line.
- A restore no longer scales the app to zero before it calls the restore API of the app, so the call can reach the app. The operator then restarts the app, and it does not repeat a restore call that did not confirm success. A `restore-from` annotation on an app type with no restore API now reports a failure.
- Report `ApiKeyRejected` when an app refuses the admin account with a 401 and the API key. The condition disappeared before.
- Apply the Subgen Jellyfin variables with a field manager of their own, so the patch cannot remove other fields of the Deployment. A `JELLYFIN_SERVER` or `JELLYFIN_TOKEN` in `spec.env` now wins over the sync.
- Refuse a `subgenSync.namespaceScope` that names another namespace. The status said success, and the pod could not read the Secret (#1129).
- Report `NoApiKey` when an app with no `apiKeySecret` refuses the admin account with a 401 (#1127).
- Name the first-run risk when a NetworkPolicy stays on an app that turns it off (#1115).
- Remember that the operator made the Cleanuparr account when later passes fail, in the new `AdminAccountCreated` condition (#1110).
- Refuse, at admission, a new `mountPath` with an empty segment, such as `/config//x`. A stored object keeps a path that it already holds (#1131).
- Refuse an empty or relative media path in `spec.nfs` of a `MediaStack`. A stored stack with such a path, or with a bad `storageSize`, is not reconciled until you fix it (#1132).
- Keep the phase and the app statuses of a `MediaStack` that the operator refuses, and say that the stack is not reconciled (#1132).
- Keep the mapping of a renamed Houndarr instance that still has the old URL of its app, and report the old URL in `ExistingRegistrationUnmanaged` instead of registering a duplicate. An instance that loses its app after a rename is now reported also when no instance takes the app name (#1044, #1085).
- Apply each ConfigMap that a pod mounts before the Deployment. A ConfigMap that the API server refuses now also holds back the Deployment, and the Event names it (#1065).
- A rate-limited admin login now delays only the next login, and the sync that needs it. Health checks, status and backups of the app run on time, and `BootstrapRateLimited` states when the operator logs in again (#1045). Each of these waits follows the `Retry-After` of the app. A rate limit on the Cleanuparr account request shows as `BootstrapCreateRateLimited` (#1140).
- Keep the skipped apps and the earlier failures in a failed Maintainerr or Subgen sync. A deleted app is now removed from each Prowlarr or Seerr that syncs its namespace, also one of another namespace. An instance with `autoRemove: false` keeps the entry, and a `CleanupSkipped` Event says when no instance matches (#1130, #1135).
- Say why a Cleanuparr or Prowlarr call failed, or why the operator did not send a Maintainerr call. The status said "operation rejected by API" (#1133).
- Skip the download-loop check of an app with no `metadata.uid`, and say so. Such apps shared one state (#1032).
- Say why a Houndarr call failed, in the log and the status condition. It said "operation rejected by API" for a refused login, a rate limit or a failed search-mode change (#1025, #1056).
- Say why a redirect was refused: another server, a status other than 307 or 308, or too many redirects (#1033).
- Mark a Houndarr registration as refused when no connection was made, so a same-name instance that a user creates later is not adopted (#1055).
- Refuse a claim size that is empty, not a quantity, or not above zero, on a `ServarrApp` and on a `MediaStack`. A `MediaStack` now has its own admission check of its quantities (#1084).
- Refuse an empty, `.` or `..` part in an NFS mount path and in `ignoredRootDirs`. An NFS mount path must be absolute. `ignoredRootDirs` must not hold the root `/`. An object that is stored with such a path is refused at its next spec change, also a change that the operator makes. A stored `ignoredRootDirs` entry that breaks this rule stops the Cleanuparr settings sync at once (#1062).
- Remove only the owner reference of the removed app when a `MediaStack` detaches a claim. It removed every owner of the claim (#1120).
- Name each app that a Maintainerr, Bazarr or Subgen sync skips, and why, in the status condition. The condition said that all apps were synced. Each sync now picks the instance with no `spec.instance` first, then by name, and Bazarr names its failed writes (#1122, #1123).
- Refuse an empty `service.ports` list. A sync used port 80 for such an app without a report (#1124).
- **Breaking:** the Helm values of Node Feature Discovery are under `nfd`, and the chart refuses the old `node-feature-discovery` key. Move each value before the upgrade.
- Install the operator chart with `nfd.enabled=true`. The values schema refused it, and the `nfd` settings never reached the subchart. NFD now applies the documented GPU detection settings, and its resource names do not change (#1114).
- Refuse an empty or blank value in every Secret that the operator reads. The operator sent an empty login or key, and the app answered with a late error. A Transmission app with no `rpc-password` Secret now stays in `ContainerCreating` until the admin Secret has a password. An existing app keeps the last password (#1109).
- Run the reconcile again when the list of apps for a cleanup finalizer fails. The app got no finalizer, and a delete left its Prowlarr or Seerr registration (#1118).
- Publish a `CredentialsRolloutSkipped` Warning Event when the admin Secret cannot be read. The pods did not roll, and only the operator log said so (#1119).
- Refuse a signed `Retry-After` value (#1112).
- Name a second Seerr or Tautulli in the `MaintainerrSyncReady` message. Maintainerr holds one of each, and the operator skipped the others without a report (#1086).
- Keep the Prowlarr cleanup finalizer when one reconcile also adds the Seerr finalizer. An app that was deleted before the next reconcile could keep its Prowlarr registration (#1116).
- Delete the NetworkPolicy of an app that turns `networkPolicy` off. The old policy stayed in the cluster and kept restricting the app. Upgrade the Helm chart too, because the delete needs new RBAC verbs (#1000).
- Read a user name and a password from one Secret with one request, so a rotation during a reconcile cannot mix an old value with a new one (#1027).
- Set the numeric user `65532` in the released image, and pin its base image to the digest that the smoke test uses (#1081).
- Report a tagging error for a download-loop app type that has no item to tag, instead of success (#1010).
- Report a Houndarr instance that loses its app, after a rename in Houndarr when another instance has the app name, in the `ExistingRegistrationUnmanaged` condition (#1011).
- Reject a `resources` CPU or memory value that is not a Kubernetes quantity, is negative, or is too large, and compare fractional values such as `1.5Gi` and `0.5m`. An update of an object that holds such a value, or a limit below its request, is now refused (#1023).
- Reject a `.` segment in a volume or NFS `mountPath`, as `..` already is (#1054). An object that holds one is now refused, also when it is stored today.
- Say that the Houndarr search-mode update was sent when its read-back fails (#1057).
- Read a Houndarr session cookie as cleared when a later `Set-Cookie` clears it (#1007).
- Create the NFS server export folders without a shell, so a path cannot run a command.
- Apply the authorized-keys Secret before the Deployment that mounts it.
- Fix the SSH bastion pod not starting for a shell user, because the `setup-ssh-home` step could not set the mode of `~/.ssh`.
- Do not adopt a Houndarr instance after Houndarr refused the registration of the app (#1017).
- Skip the download-client name check when the Cleanuparr download cleaner is off (#1018).
- Reject a `.` segment in `ignoredRootDirs`, as `..` already is (#1034). An update of an object that holds one is now refused, and the operator applies no Cleanuparr setting of a stored object until the path is corrected.
- Log a refused redirect during cleanup as a fault that needs a manual fix (#1039).
- Reject a negative or non-finite CPU quantity in the webhook, and read the `k`, `P`, `E`, `Pi`, and `Ei` memory suffixes. A very large memory quantity no longer overflows. An update can now be refused if `limits.memory` or `requests.memory` uses one of these units and the limit is below the request. An update that leaves the spec of a deleting object unchanged is not validated (#1002).
- Remove the request URL from every API client transport error. A Tautulli or SABnzbd URL holds credentials, which could reach the logs and the status conditions (#1031).
- Keep the request error message from Sonarr, Radarr, Lidarr, Prowlarr, and Seerr calls, without the URL (#1008).
- Skip an app with no `metadata.uid` in the Houndarr sync, and report it (#1009).
- Name the `.` and `..` segment rule in the `allowedPaths` error (#1012).
- Keys in `appConfig.transmission.settings` now replace only the operator default with the same name. Before, a `transmission` block dropped all the defaults. An app with its own `settings` now also gets the other defaults at each start (#888).
- The values in `appConfig.transmission.settings` now have effect. The Transmission image replaced some of them at each pod start. Check your `rpc-whitelist` and `rpc-host-whitelist-enabled` values before you upgrade, because they can now refuse the operator and your other apps (#917).
- `appConfig.transmission.peerPort` now sets the peer port of the daemon. Before, it changed only the Kubernetes ports.
- `AdminCredentialsConfigured` no longer reports success when Transmission does not ask for credentials (#942).
- Read the result of a backup that takes more than 60 seconds. The status keeps the command id in `backupStatus.pendingCommandId`, and a later reconcile counts the result, publishes the Event, and prunes. Before, such a backup was never read, and a backup that always failed looked only slow. Upgrade the CRD chart with the operator (#945).
- Report a Transmission settings re-apply that failed. The new `TransmissionSettingsApplied` condition names the keys of `appConfig.transmission.settings` that the daemon reports with another value, and a `SettingsNotApplied` Event is published (#947).
- A child app that the API server refuses no longer stops the whole `MediaStack`. The stack applies the other apps and names the refused ones in the new `ChildrenApplied` condition (#931).
- Prowlarr and Seerr sync no longer removes a registration when the operator cannot read one of the apps. The sync now names each app that fails (#926).
- Calls to Sonarr, Radarr, Lidarr, Prowlarr, and Seerr now have a timeout. An error now states a timeout, a failed connection, or a bad response, not `status: 0` (#928).
- Remove the metric series of an app that was deleted while the watch was down (#928).
- Refuse a response body of more than 32 MiB from an app that the operator calls with its own client (#936).
- Correct the default image table in the installation guide. The sync script now generates it, and CI checks it (#881).
- Say in `AppHealthy` that the Transmission probe ran without the admin credentials, and why (#855).
- Name a timeout, a connection fault, an authentication fault, or a decode fault in the Kubernetes errors of conditions and Events (#854).
- Refuse to reconcile a `ServarrApp` with no name. The operator made objects named `unknown-*` (#875).
- Name the failed instance and the cause in the `MaintainerrSyncReady`, `CleanuparrSyncReady`, and `HoundarrSyncReady` conditions (#777).
- Stop the Transmission pod at init when `adminCredentials` is set and `settings.json` cannot be updated. The pod started before, possibly with RPC authentication off. An adopted volume with wrong file ownership now needs a `chown`, see the troubleshooting guide (#918).
- Create app backups with the `Backup` command. Backup creation failed with 405 for Sonarr, Radarr, Lidarr, and Prowlarr (#934).
- Report `AppHealthy` as `Unknown` when `apiHealthCheck` is on and `apiKeySecret` is unset. The condition was absent before (#835).
- Turn the missing, cutoff, and upgrade searches on for a new Houndarr instance. The operator registered instances with all searches off, and reports a failed registration that Houndarr answered with a success status (#794).
- Report a cross-app sync failure when the operator cannot read the API key Secret of an app. Bazarr no longer disables an integration for that reason (#789).
- Turn off the Transmission RPC IP whitelist when the app has credentials. A whitelisted client is exempt from the RPC credentials, so `adminCredentials` did not apply to localhost or the LAN (#891).
- Fix the Transmission self-heal skipping completed torrents whose data was deleted. Detection now matches any local-error torrent. Removal still requires a 0% torrent after verify (#840).
- Hold back Transmission torrents when every torrent in their download directory reports missing data. The directory may be unmounted. The condition reason is `DownloadDirUnavailable` (#840).
- Report a torrent without a `hashString` as `Unknown`, not as a clean pass (#840).
- Write Transmission `settings.json` with mode 0660, so the LinuxServer init can read it (#834).
- Throttle the Transmission self-heal pass by `intervalSeconds` for every condition status. A torrent stuck in a local data error no longer runs `torrent-verify` on every reconcile (#844).
- Name the reason in the `CredentialReadError` condition when `adminCredentials` cannot be read. The message no longer blames the secret contents for an RBAC or timeout error (#846).
- Report a failed Transmission call during the self-heal pass as `RemediationRpcError`, not as pending verify. Count torrents that settle with data present on their own, and keep a torrent without a `hashString` visible when other torrents recover (#845).
- Log the cause when the Transmission settings script cannot chown or chmod `settings.json`. Fail the SSH bastion init when its `entry.sh` patch matches nothing (#849).
- Fail the init container with the cause when an `apk add` for a SABnzbd archive tool, a requested SSH shell, `rsync`, or `jq` fails. A failed install no longer hides behind a silent skip (#857).
- Store the Transmission admin `rpc-password` in Transmission's salted form, not in plaintext, in `settings.json`. The operator derives the hash into a `<app>-rpc-password` Secret, and the pod mounts it as the `password` file (#848).
- Report a torrent whose `percentDone` is missing as unknown progress, not as data present, in the `DownloadDataHealthy` condition and in the `DownloadDataMissing` event note (#856).
- Keep a stopped torrent with no error from blocking the unmounted-directory hold-back, so erroring torrents in a missing mount stay held (#847).
- Publish an `AdminCredentialsUnreadable` Warning Event when a Transmission app's `adminCredentials` Secret is missing or has no `password` key. The pod cannot start until the Secret is readable (#848).
- Reject a Transmission app whose `adminCredentials.secretName` is `<app>-rpc-password`. The operator uses that name for the derived Secret (#848).

## [1.4.1] - 2026-09-01

Fixes instance registration for all three companion apps added in 1.4.0 — Cleanuparr and Houndarr
both failed every registration attempt outright, and the admission webhook rejected any
`spec.appConfig.unpackerr` block before it could even reach a running Unpackerr.

### Fixed

- Fix Cleanuparr instance registration always failing with a 400. `ArrInstanceRequest.Version` is
  required server-side; the operator never sent it (#796).
- Fix Houndarr instance registration always failing. The CSRF token was sent as a `csrf_token`
  form field instead of the `X-CSRF-Token` header — Houndarr's CSRF check consumes the request
  body itself when the header is absent, so every other field came back "missing" (422). The
  create request also needs `connection_verified=true` or the server rejects it outright; Houndarr
  re-probes the *arr instance independently regardless, so this only satisfies a UI-state flag,
  not real validation (#797).
- Fix the admission webhook rejecting any `spec.appConfig.unpackerr` block with a false
  "appConfig variant does not match app type" error — the `Unpackerr` variant was never added to
  `validate_app_config_match`'s match arms (#795).

## [1.4.0] - 2026-09-01

Adds Unpackerr, Cleanuparr, and Houndarr as companion apps, and fixes a `webhook.port` Helm value
that never actually reached the running operator. The bulk of this release fails closed instead of
silently defaulting: every environment-variable read, persistence collision check, and
Kubernetes Event/Condition message now either surfaces a real problem or gets sanitized, rather
than swallowing it, substituting an unnoticed default, or leaking upstream error detail. Also fixes
a CRD schema bug that silently pruned the legacy `overseerrSync` field, and bumps default images
across the board — including SABnzbd to 5.1.1, which closes a critical authentication-bypass
vulnerability in 5.1.0 and earlier.

### Added

- Add Unpackerr, Cleanuparr, and Houndarr as companion apps. Unpackerr extracts archives for
  Sonarr/Radarr/Lidarr/Readarr after download; it has no live API, so an init container seeds
  `/config/unpackerr.conf` once, at pod creation, from `spec.appConfig.unpackerr`. Cleanuparr
  removes stalled/blocked/malicious downloads and triggers re-searches; set `cleanuparrSync.enabled`
  to auto-register discovered Sonarr/Radarr instances via its JSON API (reuses `apiKeySecret`, same
  as Maintainerr). Houndarr runs rate-limited missing/cutoff/upgrade searches; it has no
  registration API of its own, so `houndarrSync` logs in with `adminCredentialsSecret` and drives
  its settings form directly — a stopgap until Houndarr gains a proper API (#775). Cleanuparr and
  Houndarr share the same idempotent list-then-register sync logic Maintainerr already used for
  Sonarr/Radarr, now extracted into one shared code path. New `CleanuparrSyncReady` and
  `HoundarrSyncReady` status conditions report each sync's health (#604, #605, #606).
- Add a `webhook.port` Helm value (default `9443`). The Service hardcoded `targetPort: 9443` and
  the Deployment hardcoded `containerPort: 9443`, so `WEBHOOK_PORT` was never actually usable —
  setting it moved the operator's listener and left the API server dialing a port nothing was on.
  The one value now drives the container port, the Service target, and the operator's own
  `WEBHOOK_PORT` together (#732).

### Image Updates

- **SABnzbd**: `4.5.5` -> `5.1.1`
  - Fixes a critical authentication-bypass vulnerability (GHSA-xrfq-jhgh-wqch) in 5.1.0 and
    earlier: an attacker who can reach SABnzbd's own web login could obtain a valid session even
    behind a username/password, exposing everything in SABnzbd. You're affected only if that web
    interface is reachable by an untrusted party — check `External internet access` is not set
    beyond its default `No access`. If you were exposed, rotate the SABnzbd username/password,
    its API key, and any Usenet/indexer/notification credentials stored in it.
  - 5.0.0 adds NNTP Pipelining and Direct Write (both opt-in for existing servers; new servers
    default to pipelining) and reworks the article cache; upgrading from before SABnzbd 3.0.0
    requires a manual queue repair.
- **Tautulli**: `2.17.2` -> `2.18.1`
  - Fixes a path-traversal bug in update-tarfile extraction and a Plex-token leak via a
    case-sensitive URL bypass in `pms_image_proxy` (both in 2.18.0), and a guest-user API
    permission bug that let a guest read another user's history (2.18.1).
  - Adds anonymous system-analytics telemetry, with an opt-out toggle in the setup wizard and
    settings page (2.18.0).
- **Maintainerr**: `3.15.2` -> `3.26.0`
  - Adds anonymous weekly telemetry; opt out with the `TELEMETRY=off` environment variable
    (3.25.0).
  - Hardens the appliance against cross-origin reads, unvalidated settings bodies, HTML in
    email, and world-writable code (3.22.0).
  - Adds Sportarr as a native application connection and metadata provider (3.20.0, 3.26.0).
- **Jackett**: `0.24.2424` -> `0.24.2486` (indexer-definition rollups)

### Fixed

- Fix `scripts/smoke-test-local.sh` leaving a developer's kubectl context pointed at a deleted
  namespace after every run, instead of restoring the namespace it had before the script ran.
  The script also now refuses to run at all against a cluster it can't identify as a local one
  (`kind`/`k3d`/`docker-desktop`/`rancher-desktop`), rather than proceeding on an unrecognized
  cluster that could be shared or production (#762).
- Fix an app's startup probe giving up too early when many apps deploy at once. Deploying a full
  MediaStack briefly saturates a modest node's CPU while every container starts, which can stretch
  a slow-starting app's own startup work well past the previous 300s budget — kubelet then kills
  and restarts the container before it gets a real chance. Raised the budget to 600s (#764).
- Fix every environment-variable read in the operator treating "you never set this" and "you set
  this to something I can't read" as the same thing — a value that isn't valid UTF-8 was silently
  discarded and the built-in default applied with no log line at all. A genuinely unset variable
  logs at `debug!`. An unreadable one now either warns and names the variable, or stops the
  operator outright where a default would change a security or availability posture (see below).
  Covers `WATCH_ALL_NAMESPACES`, `WATCH_NAMESPACE`, `POD_NAME`, `WEBHOOK_ENABLED`, `WEBHOOK_PORT`,
  the `WEBHOOK_TLS_*` paths, and the `DEFAULT_IMAGE_*` overrides (#725, #726, #730, #732).
- Refuse to start when a webhook or scoping variable is set to a value the operator can't use,
  rather than quietly substituting a default. That's `WEBHOOK_PORT` (unparseable, or `0`),
  `WEBHOOK_ENABLED` (anything outside `true`/`false`/`1`/`0`/`yes`/`no` — `on` and `y` used to
  mean `false`), an empty `WEBHOOK_TLS_DIR`/`WEBHOOK_TLS_CERT`/`WEBHOOK_TLS_KEY`, and an
  unreadable `WATCH_NAMESPACE`. The reason a fallback was wrong for these is that it *worked*: the
  chart mounts a valid cert at the default path, so an unreadable `WEBHOOK_TLS_CERT` came up
  healthy serving a certificate nobody picked, and an unreadable `WATCH_NAMESPACE` widened the
  operator from one namespace to the whole cluster. `WATCH_ALL_NAMESPACES` and `POD_NAME` keep the
  old lenient behavior on purpose — `false` is the narrower scope, so its default is already
  fail-safe (#732, #733, #739).
- Fix a webhook that can't start leaving the operator running and reporting itself healthy. A
  missing cert file, an unparseable PEM, a cert/key mismatch, a denied read on the mounted secret,
  or a port already in use all reduced to one `error!` line while `/readyz` kept returning 200 —
  and with `failurePolicy: Fail`, every `ServarrApp` write in the cluster failed. It now takes the
  operator down with it, same as the metrics server already did (#733).
- Read the `WEBHOOK_TLS_*` paths as `OsString` instead of UTF-8 text, so a filesystem path that
  isn't valid UTF-8 just works rather than being discarded (#733).
- Fix an unusable `RUST_LOG` being discarded in silence — a malformed filter directive (or a
  non-UTF-8 value) dropped the operator to its default `servarr_operator=info,kube=info` filter
  with nothing to say so. It now warns and names the parse error. The Helm chart always sets
  `RUST_LOG`, so this fired on a real, user-edited value rather than a hypothetical one (#731).
- Fix an empty `WATCH_NAMESPACE` silently widening the operator from one namespace to the whole
  cluster. The existing `cluster-scoped mode` line never said why it chose that; an empty value
  now warns on its own (#731).
- Reject `WEBHOOK_PORT=0` instead of binding an OS-assigned random port while the Service keeps
  routing to the configured one — with `failurePolicy: Fail` on the validating webhook, that
  combination failed every `ServarrApp` write in the cluster, and the only clue was a startup
  line reading `0.0.0.0:0`. Both `0` and an unparseable value now stop the operator (#731, #732).
- Fix an unreadable `DEFAULT_IMAGE_<APP>_TAG` or `DEFAULT_IMAGE_<APP>_REPO` producing an image
  nobody asked for. `DEFAULT_IMAGE_SONARR_REPO=myrepo/sonarr` plus a `_TAG` the operator couldn't
  read gave you `myrepo/sonarr:<whatever tag the operator ships>` — a pairing that may not exist
  in the registry, or may exist and be the wrong build. An unreadable half now drops that app's
  whole override, so the matching built-in default applies instead of a mix. An *unset* tag is
  unchanged: the chart renders `value: ""` when you override only `repository`, and the built-in
  tag filling that in is the point (#38, #734).
- Fix the image-override startup line printing the raw override rather than the image that will
  actually be pulled — an override setting only `repository` logged an empty tag, so you couldn't
  tell from the logs which image you were getting. It now logs the merged result (#734).
- Fix any app's default image silently sticking on a `helm upgrade --reuse-values` upgrade —
  generalizes the 1.3.1 Seerr-only stale-image detection into a `StaleDefaultImage` Warning Event
  that fires for every app whose env-supplied default image no longer matches the running
  operator's own built-in default (#638). `docs/installation.md` now recommends
  `--reset-then-reuse-values` (Helm 3.14+) over `--reuse-values` for upgrades.
- Fix a stuck `MediaStack` orphan's `OrphanCleanupHealthy` condition reporting "may
  self-resolve" for a PVC-detach failure that never will — a `401`/`403` (expired credential,
  missing RBAC) is now labeled separately from a genuinely transient `5xx`/network failure, so
  on-call doesn't wait on a retry that was never going to clear it (#610).
- Fix a drift correction failing outright when the advisory `DriftDetected` Event couldn't be
  published (an `events.k8s.io` RBAC hiccup) — it's now logged and counted instead of aborting an
  otherwise-successful reconcile (#646).
- Fix several `ServarrApp` reconcile Events (`ReconcileError`, `BackupStarted`,
  `BackupCompleted`, `BackupFailed`, and others) silently discarding a publish failure with no
  log line — all now warn and increment a new `servarr_operator_event_publish_failures_total`
  metric, so persistent Events-API breakage is visible instead of only missing Events (#646).
- Reject a literal `..` segment in a persistence `mountPath` outright, instead of silently
  accepting one that reaches the pod spec as a non-canonical string when it doesn't collide with
  anything (#487).
- Fix the reserved-mount collision error to always name the `mountPath` the user actually wrote,
  instead of sometimes showing the reserved path's own literal (#712).
- Fix a stuck orphan's PVC ownerReference never getting detached when `spec.persistence` has a
  mount-path collision the webhook missed — `cleanup_orphaned_children` now falls back to a
  namespace-wide PVC lookup scoped by ownerReference (never by label, so it can't touch a PVC it
  doesn't own) instead of giving up, so the child's PVC — and any later stack delete — stays
  protected even when the spec can't be resolved (#673, #719).
- Fix the admission webhook silently admitting a `ServarrApp`/`MediaStack` with zero persistence
  validation when its app type had no compiled defaults — it now rejects the object instead
  (#716).
- Fix the admission webhook silently admitting an UPDATE whose stored spec fails to parse (or is
  missing entirely) — `validate_identity_immutable` now rejects the object instead of skipping
  the `spec.app`/`spec.instance` immutability check (#720).
- Fix `MediaStack` child-readiness read-back treating a real API/network error the same as "not
  ready yet" — a failed status read now warns with the underlying error instead of silently
  falling through to `false` (#721).
- Fix a stuck orphan's failed child delete (after a successful PVC detach) being visible only in
  operator logs — it now surfaces via the `OrphanCleanupHealthy` status condition like the other
  failure buckets (#722).
- Fix the version number in the `UpdateAvailable` condition being copied straight out of the app's
  update API with no length limit and no character filter. Two things went wrong with that. A long
  enough value pushed the condition message past the 32768 bytes Kubernetes allows, so the status
  patch was rejected and the app reconciled in a loop; and whatever the app returned was shown to
  you verbatim. The version is now filtered to the characters a version number actually uses and
  capped, and a value that survives neither is reported as "A new version is available" rather than
  costing you the whole condition (#744).
- Fix `servarr_operator_event_publish_failures_total` not counting the two events the finalizer
  cleanup path publishes. One of those sites discarded its publish failure outright and the other
  only logged it, so an `events.k8s.io` outage during cleanup showed up in neither the metric nor,
  for the first site, anywhere at all (#708).
- Fix the operator logging that it failed to publish an event without saying which app it was for.
  None of these log lines carried the object name, so on a cluster-wide operator the line named a
  reason and nothing else (#744).
- Fix an `events.k8s.io` hiccup failing a reconcile that had already succeeded. The terminal
  `ReconcileSuccess` event was the one event this operator published without going through the
  shared helper, and a failed publish returned an error — so an otherwise-complete reconcile took
  the error-backoff requeue path and repeated real work for the sake of one informational write.
  Three signals disagreed about the same reconcile, too: the success counter had already recorded
  a success, the reconcile reported a failure, and the publish-failure metric stayed at zero
  because that site never incremented it. The publish is now advisory like every other event —
  it warns, names the app, and counts the failure under
  `servarr_operator_event_publish_failures_total{reason="ReconcileSuccess"}`. If you alert on
  reconcile errors, Events-API blips will stop showing up there; watch that metric instead (#746).
- Fix a long event note costing you the whole event. `events.k8s.io/v1` rejects a note over 1024
  bytes, so the publish failed outright rather than delivering a shortened message. Individual
  call sites capped their own input, which left every new site to remember the limit on its own.
  The cap now lives in the one function every note passes through, and it cuts on a character
  boundary so a multibyte character can't be split (#747).
- Fix a failed ServarrApp list silently leaving `servarr_operator_managed_apps` stuck at its last
  value — an RBAC change or an API server under pressure now warns and counts under a new
  `servarr_operator_managed_apps_list_failures_total` metric instead of a gauge that looks
  current forever (#751).
- Fix `error_policy`'s `ReconcileError` event publish running in a detached task with the handle
  dropped, so a shutdown before that task got polled skipped the publish, and with it the
  failure metric that lives inside it. The publish is now tracked and drained on shutdown
  instead (#752).
- Fix the same stale-gauge bug in `servarr_operator_managed_stacks`, found while fixing #751 — a
  failed MediaStack list now warns and counts under a new
  `servarr_operator_managed_stacks_list_failures_total` metric (#753).
- Fix backup-retention pruning silently skipping when listing existing backups failed, letting
  old backups accumulate past retention with nothing to say pruning didn't run. It now warns and
  counts under `servarr_operator_backup_operations_total{operation="prune",result="error"}` (#753).
- Fix #752's shutdown drain only running when `controller::run` happened to win the race in
  `main.rs`'s `tokio::select!` against the webhook server, the metrics server, and
  `media_stack_controller::run`. On a normal `SIGTERM` both controllers wind down around the same
  time, so whichever future resolved first cancelled the others mid-poll — including a drain still
  waiting on an in-flight `ReconcileError` Event publish. The drain now runs once, process-wide,
  after the `select!` resolves regardless of which branch won, bounded by a 5s timeout so a hung
  publish can't block shutdown past `terminationGracePeriodSeconds`. A publish abandoned at that
  timeout now also counts under `servarr_operator_event_publish_failures_total{reason="ShutdownTimeout"}`
  instead of only logging (#755).
- Fix Kubernetes silently dropping a manifest that still spells the legacy `overseerrSync` field,
  instead of accepting or rejecting it. The field-level alias existed in Rust
  (`#[serde(alias = "overseerrSync")]`) but never reached the generated CRD schema — schemars
  can't add a sibling property key for an alias on an object-typed field the way it does for the
  `AppType` enum alias, so the CRD only ever declared `seerrSync`. Kubernetes' structural schema
  then silently pruned any `overseerrSync` a manifest still used, which is worse than a loud
  rejection. Both `ServarrApp`'s and `MediaStack`'s generated CRD schemas now declare
  `overseerrSync` alongside `seerrSync` (#545). Also corrects a stale `docs/troubleshooting.md`
  claim that the operator auto-registers the CRD on startup — it only performs a read-only
  staleness check (#563).
- Fix the Prowlarr/Seerr finalizer-cleanup path logging every non-404 failure identically,
  giving on-call no way to tell a permission/config problem that needs a manual fix from one
  that will clear on its own without reading pod logs. A 401/403 or credential failure is now
  logged separately from a genuinely transient one; the tenant-visible `CleanupFailed` Event is
  unchanged, since revealing which category fired would itself leak operator control-plane state
  (#669, #674). Also adds a debug-level log line distinguishing a PVC 404 because it was already
  detached from one because the computed name never matched a real PVC (#670).

### Changed

- CI now enforces a per-file coverage floor alongside the aggregate one. An aggregate threshold
  passes happily while one module sits far below the line and another sits near 100%, so
  `.coverage-floors` records a floor per file and `scripts/check-coverage.sh` fails the build when
  any file drops below its own. A file with no entry uses a default floor, so a new module added
  without tests cannot slip through. Both gates read a single `cargo llvm-cov` JSON report, so
  coverage is still measured once per CI run (#643).
- The coverage step in the branch CI workflow no longer pipes its result through `tee`. That pipe
  ran without `pipefail`, so it masked the exit code — the same defect #70 fixed once already, in
  the same place. The gate's exit status is now the step's status (#643).
- Raised the workspace coverage threshold from 86% to 90%. Line coverage currently measures
  91.25%. `controller.rs`, the module that motivated the original 75% floor, is at 87.73% —
  it was 43.21% when that issue was written (#71).
- `WEBHOOK_ENABLED` now accepts the same values `WATCH_ALL_NAMESPACES` already did — `true`/`false`,
  `1`/`0`, and `yes`/`no`, each case-insensitively — and warns on anything else. It previously
  matched only the exact strings `true` and `1`, so `WEBHOOK_ENABLED=TRUE` silently left the
  admission webhook switched off. Such a value now switches it on. The default when the variable is
  unset is still `false` (#730).
- `Condition::fail` now requires a sanitized message type instead of a plain string, closing a
  gap where a future code change could have leaked raw API-server error detail into a
  tenant-visible status Condition. No existing Condition message changes as a result (#668).
- `Condition::ok` and `Condition::unknown` now also require that same sanitized message type —
  the last two ways to build a tenant-visible Condition without going through it. No existing
  Condition message changes as a result (#709).
- `EnvError`'s `reason` field is now `&'static str` instead of `impl Into<String>`, so the type
  system enforces the "never log the value, only the variable name and length" rule the doc
  comment already stated. Every current call site was already clean, so this only closes the door
  on a future one interpolating a credential-bearing value into a log line (#740).
- `Context`'s fields (`client`, `image_overrides`, `legacy_image_override_apps`, `reporter`,
  `watch_namespace`, `app_api_base_override`, `event_publish_tasks`) are now `pub(crate)` instead
  of `pub`. Any code with crate access could previously build a `Context` via struct literal and
  skip the `WATCH_NAMESPACE` validation `Context::new` performs, silently widening the operator
  from namespace-scoped to cluster-scoped with no startup log line (#757).
- Persistence mount-path collision detection now resolves known base-image symlink aliases
  (`/var/run` -> `/run`, `/var/lock` -> `/run/lock`) before comparing, so an override spelled
  through the symlinked form now correctly collides with the reserved real path — a spec that
  previously applied cleanly through this gap is now rejected (#484).
- Add a volume-*name* collision guard alongside the existing mount-path one — a user-supplied
  volume name colliding with an operator-reserved name, or via the `nfs-<name>` prefix an NFS
  mount gets in the actual pod spec, is now rejected (#485).
- All persistence collision checks (mount-path, volume-name, and the `..` rejection above) now
  also run at CRD admission time via the validating webhook, instead of only at reconcile — a
  colliding spec is rejected at `kubectl apply` time instead of only failing on the next
  reconcile (#486).
- Kubernetes Event notes now require the same sanitized message type status Conditions already
  did, closing the gap #668 closed for Conditions. Event notes are tenant-visible through
  `kubectl get events` and took a plain string, so nothing stopped a future code change from
  interpolating a raw API-server error or an upstream response body into one. No existing event
  note changes as a result (#747).

## [1.3.1] - 2026-08-27

Closes out the Overseerr → Seerr migration started in 1.3.0 — the CRD schema now accepts the
legacy `overseerrSync` field spelling, not just the `app: Overseerr` enum value, and stale
image/auth fallbacks now surface as Warning Events instead of only a log line; hardens
Transmission's download-data self-heal against false-positive removals and oversized Events; makes
MediaStack's orphan cleanup safe against a stuck PVC detach, with the stuck state now visible on
status; and adds a startup check that warns when installed CRDs lag the running operator build.

### Added

- Add `docs/upgrade-1.3.md`, a full 1.2.x → 1.3.x migration guide covering the Overseerr→Seerr
  rename, the legacy `appConfig.transmission.auth` conflict, `apiKeySecret` requirements for
  `apiHealthCheck`, and the Transmission download-data self-heal opt-ins.
- Add a startup check that warns when the installed CRDs are missing a field the running operator
  build expects, catching a missed `servarr-crds` upgrade before it silently drops config (#543).

### Image Updates

- **Transmission**: `4.1.2` -> `4.1.3`
- **Jackett**: `0.24.2304` -> `0.24.2424` (indexer-definition rollups)

### Fixed

- Fix `MediaStack` reconcile wedging permanently in an error loop when an app entry renamed from
  `Overseerr` to `Seerr` — the old child `ServarrApp` was deleted only after trying to apply the
  new one, which the admission webhook rejected as a duplicate instance (#533).
- Fix a stale `DEFAULT_IMAGE_OVERSEERR_*` env var (e.g. from a Helm release upgraded with
  `--reuse-values`) silently driving a `Seerr` app's image with only a startup log line to notice
  — the operator now publishes a `DeprecatedImageOverride` Warning Event when the fallback is
  actually in effect (#534).
- Fix `Seerr` apps unable to write their config after an Overseerr→Seerr migration, because the
  inherited config volume stayed owned by the old app's uid/gid and Seerr runs as a fixed,
  non-configurable `1000:1000` — the operator now migrates ownership automatically on first
  reconcile after the transition (#535).
- Fix `kubectl apply` of a pre-1.3 manifest spelled `app: Overseerr` being rejected outright by the
  CRD's structural schema, even though already-stored objects with that spelling kept reconciling
  fine — the CRD schema now accepts the legacy value too (#540).
- Fix `Transmission` reconcile failing outright (SSA 500, duplicate `USER`/`PASS` env vars) when
  both `spec.adminCredentials` and the legacy `spec.appConfig.transmission.auth` were set —
  `adminCredentials` now wins and the legacy block is skipped instead of conflicting (#536).
- Fix the Transmission download-data self-heal losing track of orphaned torrents after
  Transmission rewrote its own error message during verify (`"no data found"` -> `"no data was
  found"`), which silently escaped the removal predicate — now matches on the error code instead
  of the message text, and additionally requires `percentDone == 0.0` so a transient local I/O
  fault (permissions, full disk, read-only remount) sharing the same error code can't trigger
  torrent removal on an otherwise-healthy session (#537).
- Fix the `DownloadDataMissing` event never publishing for large stale-torrent batches because its
  note exceeded the Kubernetes Events API's 1024-character limit — the torrent-id list is now
  truncated (#538).
- Fix a spurious root-user warning logged on every reconcile for apps that intentionally run as
  root by design (e.g. `SshBastion`) — the warning now only fires when running as root deviates
  from the app's own default (#539).
- Fix the legacy `appConfig.transmission.auth` config being silently dropped with no signal —
  the operator now publishes a `DeprecatedTransmissionAuth` Warning Event and log warning so
  users upgrading from 1.2 know to remove it (#542).
- Fix orphan cleanup deleting a renamed/removed app's `ServarrApp` CR even when detaching its
  PVC's ownership failed first, letting Kubernetes' cascading garbage collection destroy the
  still-owned config PVC along with it — the delete is now skipped and retried on the next
  reconcile until detach fully succeeds, and a new `OrphanCleanupHealthy` status condition
  surfaces a stuck orphan instead of leaving it visible only in pod logs (#562).
- Fix `kubectl apply` of a manifest still spelled `overseerrSync` being silently pruned by the
  CRD's structural schema instead of rejected or accepted — unlike the `app: Overseerr` enum
  value (#540), the field's legacy alias wasn't reflected into the generated schema at all, so
  the config silently vanished on apply with no error. The CRD schema now accepts both spellings
  for both the `ServarrApp` and `MediaStack` CRDs (#545).
- Fix `docs/troubleshooting.md` incorrectly claiming the operator auto-registers the CRD on
  startup and recommending `create`/`patch` RBAC verbs for it — the operator only ever performs
  a read-only startup staleness check (#543), scoped to `get` on the two CRDs it uses (#563).

## [1.3.0] - 2026-08-07

Migrates Overseerr support to its successor, Seerr; adds Transmission download-data self-heal and
fixes the `apiHealthCheck.intervalSeconds` throttle; hardens persistence (a way to intentionally
drop a default volume, stronger mount-path collision detection); and sweeps the controller/webhook
to stop leaking raw upstream/Kubernetes errors into tenant-visible status and Events.

### Added

- Add `persistence.removedDefaultVolumes` to `ServarrApp` and `MediaStack`. The automatic
  restore added for #367 always brings back a default volume a persistence override drops —
  this field lets you say "I mean to drop this one" instead. Entries must name an actual
  default volume for the app type; a typo is rejected at admission rather than silently
  no-opping (#386).
- Add detection and self-healing for Transmission torrents whose on-disk data has gone missing
  (e.g. an external cleanup job deleted files a torrent still references). When
  `apiHealthCheck.enabled` is set on a `Transmission` app, the operator now detects affected
  torrents, triggers Transmission's own re-verify, and removes torrents confirmed still broken
  once that verify settles — reported via a `DownloadDataMissing` Event and a new
  `DownloadDataHealthy` status condition (#483).

### Changed

- Two persistence entries mounting at the same path now fail the reconcile with a clear error
  naming both volumes and the colliding path, instead of producing an invalid pod spec the API
  server silently rejects (#386).
- `ReconcileError` Kubernetes Events for app-configuration problems (e.g. the mount-path
  collision above) now include the actual cause instead of a generic "Application
  configuration error" — the cause is always derived from your own spec, so nothing internal
  leaks (#386).
- The mount-path collision check above now also catches a persistence override colliding with
  a mount the operator injects itself (Transmission's `/watch` dir and admin-credentials
  script, Prowlarr's custom-indexer-definitions dir, SSH bastion's `authorized-keys` mount),
  not just other persistence entries, and normalizes trailing/doubled slashes so
  `/downloads//` is caught the same as `/downloads/` (#402).
- The mount-path collision check now also collapses `..` segments, so a persistence override
  like `mountPath: /watch/foo/../../watch` is recognized as the same real path as the reserved
  `/watch` instead of slipping past the check as a "different" path. A spec relying on this gap
  to shadow an operator-reserved mount now correctly fails the reconcile instead of silently
  producing two `volumeMounts` at the same location (#465).
- Update default Overseerr image `linuxserver/overseerr:1.35.0` -> `ghcr.io/seerr-team/seerr:v3.4.1`
  (repository moved). Overseerr is unmaintained (upstream archived 2026-02-15); its team merged
  with Jellyseerr to form **Seerr**, the actively maintained successor. `AppType::Overseerr` is
  renamed to `AppType::Seerr` — existing `ServarrApp`/`MediaStack` CRs spelled `app: Overseerr` (or
  `overseerrSync`) keep reconciling via a backward-compat alias, but a fresh `kubectl apply` of an
  old manifest still spelled that way will be rejected: the generated CRD schema's `enum` list only
  includes `Seerr`, since `schemars` doesn't propagate serde aliases into the schema it emits.
  Update `app: Overseerr` to `app: Seerr` (and `overseerrSync` to `seerrSync`) in any manifest you
  re-apply. Existing deployments upgrade in place with no data migration needed: Seerr detects an
  inherited Overseerr database on first boot and migrates it automatically, and the operator now
  mounts the app's `config` volume at `/app/config` (was `/config`) and runs it as a fixed UID/GID
  1000 (Seerr's image runs as a non-configurable `node` user, unlike the LinuxServer image it
  replaces). Take a PVC snapshot before upgrading an existing Overseerr app, per the usual guidance
  for any operator-managed change that replaces a running deployment — see `docs/backup-restore.md`.
  The `OverseerrSyncReady` status condition and `OverseerrSync`/`OverseerrCleanup` Event reasons are
  renamed to `SeerrSyncReady`/`SeerrSync`/`SeerrCleanup` — update any `kubectl wait
  --for=condition=...` gate or event-reason alert that references the old names. Because
  `Deployment.spec.selector` is immutable and its `app.kubernetes.io/name` label value changes with
  the rename, the operator recreates (not patches) an existing Overseerr app's Deployment the first
  time it reconciles after upgrade — a one-time pod restart, not a crash loop. If you set a Helm
  `defaultImages.overseerr` override, rename it to `defaultImages.seerr` — the operator still reads
  the old `DEFAULT_IMAGE_OVERSEERR_REPO`/`_TAG` env vars as a fallback (with a startup warning) so
  the override doesn't silently stop applying, but that fallback is not permanent (#44).
- Reduce Transmission health-check overhead: the operator now resolves the adminCredentials
  secret and builds the Transmission RPC client once per reconcile instead of once per health
  check, halving Secret reads and session-ID handshakes for Transmission apps with both the
  general API health check and the download-client self-heal check enabled (#499).
- Enforce `apiHealthCheck.intervalSeconds`, which was documented but never read: a healthy
  (`True`) health condition is re-polled only after the interval elapses, while error, `Unknown`,
  and `False` conditions re-poll immediately and `intervalSeconds: 0` probes on every reconcile
  (#506).
- Drop the unused `apiKeySecret` requirement from the Transmission API health check: the probe
  now authenticates with `adminCredentials` when configured, so `app: Transmission` CRs no longer
  need an `apiKeySecret` just to enable health checking or the download-data self-heal (#509).
- Clarify that `apiHealthCheck.intervalSeconds` does not bound the Transmission
  admin-credentials sync RPC: that sync runs on every reconcile regardless of the interval, by
  design — Transmission's LSIO container image resets RPC authentication on every restart, and
  the sync is the only mechanism that re-enables it, so it must not wait out an interval after a
  restart (#517).

### Removed

- Remove the half-working Lidarr YouTube Downloader sidecar (no upstream image we control, superseded by yt-dlp download support). `spec.appConfig.lidarr.youtubeDownloader` and its `LidarrYoutubeDownloaderSpec` are gone from the CRD — with structural pruning the field is silently dropped on apply, so any `ServarrApp` still setting it simply stops getting the sidecar on the next reconcile (#362).

### Fixed

- Fix half-set Transmission credentials silently producing an unauthenticated client:
  `TransmissionClient::new` now errors when only one of username/password is present, and the
  health-check path reuses the resolved adminCredentials client instead of falling back to a
  partially authenticated one on the destructive download-health pass (#505, #508).
- Fix status conditions always reporting HTTP status 0 for Sonarr/Radarr/Lidarr/Prowlarr/
  Overseerr API errors instead of the real upstream status (#406).
- Fix ~60 call sites across the controller writing raw Kubernetes API errors, secret-read
  errors, or upstream API errors straight into status conditions and Events instead of a
  sanitized summary (#407).
- Fix the admission webhook echoing the raw Kubernetes API-server error (RBAC denial text,
  service-account names) back to `kubectl apply` when its duplicate-instance check fails —
  the rejection message now carries only the HTTP status code (#422). Two log-only
  cleanup-failure warnings in the media-stack controller were sanitized the same way (#423).
- Fix HTTPRoute, TCPRoute, and Certificate builders silently treating a resource-construction
  bug as "not configured" instead of surfacing it as an error (#399).
- Fix SSH bastion host key changing after a persistence override (e.g. a MediaStack's
  stack-wide `persistence.volumes` applied to a bastion with no per-app override) silently
  dropped the `host-keys` PVC volume, causing the bastion to generate a fresh SSH host key
  on next deploy and breaking every client's `known_hosts` trust (#305). This protection is
  now generalized to every app type's default persistence volumes, not just SshBastion's
  `host-keys` — a persistence override can no longer silently drop Subgen's `models` volume,
  the `downloads` volume on Sonarr/Radarr/Lidarr/SABnzbd/Transmission, or Maintainerr's
  relocated `config` volume (#367).
- Fix the Deployment, Service, NetworkPolicy, PVC, HTTPRoute, and TCPRoute builders silently
  applying an empty or invalid resource — or, for HTTPRoute/TCPRoute, panicking — instead of
  failing the reconcile loudly when an app's compiled defaults fail to load (#368).
- Fix a Kubernetes Event publish failure (RBAC restriction, API server unavailable, namespace
  being torn down) being silently discarded instead of logged, across every Event the operator
  publishes (#403).
- Fix `persistence.removedDefaultVolumes` not deduplicating a name listed twice within a
  single layer when merging a MediaStack's stack-wide persistence with a member app's own
  override (#401).
- Emit a Kubernetes Warning Event (reason `CleanupFailed`) when finalizer cleanup of a deleted
  Prowlarr or Overseerr registration fails, instead of leaving the failure visible only in
  operator logs — the Event carries a tenant-safe summary of the failure, and no Event is
  published on success or when there is nothing to clean up (#444).
- Fix the `apiHealthCheck.intervalSeconds` throttle failing open (running the poll) when an
  existing status condition's `lastTransitionTime` was missing or unparseable. That was safe for
  the read-only API health probe, but on the destructive Transmission download-client self-heal
  pass (torrent-verify, and torrent-remove when `autoRemoveOrphanedTorrents` is set) a corrupt
  timestamp meant the self-heal ran unthrottled on every reconcile instead of at most once per
  `intervalSeconds`. The self-heal pass now fails closed on a corrupt timestamp — treating it as
  throttled and repairing the timestamp so it self-heals on a later reconcile rather than being
  wedged indefinitely — while the read-only health probe keeps its existing lenient behavior
  (#519).
- Fix Prowlarr/Overseerr finalizer cleanup silently giving up on a transient failure (e.g. a
  Kubernetes API hiccup listing ServarrApps) instead of retrying — the finalizer was dropped and
  the CR deleted regardless of outcome, permanently orphaning the downstream registration with no
  way to notice. Cleanup failures are now classified as terminal (the registration is provably
  already gone — treated as success) or transient (finalizer kept, cleanup retried) (#451).
- Fix Transmission self-heal removing a torrent confirmed to have missing on-disk data
  whenever `apiHealthCheck.enabled` was set, with no separate consent for the destructive
  removal step — an app that already had the flag enabled before self-heal shipped would start
  deleting torrent entries on its next reconcile after upgrading. Removal now additionally
  requires `apiHealthCheck.autoRemoveOrphanedTorrents: true`, which defaults to `false`;
  detection, the `DownloadDataMissing` Event, and the `DownloadDataHealthy` condition still
  fire under `enabled` alone (#498).
- Fix Transmission self-heal addressing torrents by their process-local numeric id, which
  Transmission reassigns from a per-process counter that resets on daemon restart. A restart
  landing inside the ~1s detect-to-remediate window could make `torrent-verify`/`torrent-remove`
  act on a different torrent than the one detected. The operator now addresses torrents by
  their stable content hash instead (#500).

### Security

- Fix several Kubernetes Events and status conditions (`AdminCredentialsConfigured`,
  `AppHealthy`, backup/restore results, `BazarrSyncReady`, `MaintainerrSyncReady`) including
  raw upstream API error text, including the response body, instead of a sanitized summary.
  For admin-credential sync in particular, an upstream app that echoed a rejected request body
  back could have put the plaintext admin password into `.status.conditions[].message`,
  readable by anyone with `get servarrapps` in the namespace (#398).
- Mark the Transmission, Sonarr/Radarr/Lidarr/Prowlarr, and Maintainerr API clients' credential
  headers (`Authorization: Basic ...`, `X-Api-Key`) as sensitive on the underlying HTTP client,
  so they're redacted rather than printed in full if a client is ever `Debug`-formatted (e.g. an
  errant `tracing::debug!(?client, ...)`) — closes the gap before any such call site exists.
- Fix the Transmission self-heal credential fail-closed gate only catching a *partial*
  adminCredentials read failure (one of username/password unreadable), not a *total* one (both
  unreadable — e.g. the secret was deleted or renamed) — a total failure could proceed
  unauthenticated on the destructive torrent-remove path instead of failing closed like the
  partial case already did.
- Fix admin credentials and API keys leaking into `status.conditions[]` and Kubernetes Events
  when Sabnzbd or Tautulli returned a transport error (connection refused, timeout, etc.)
  during credential setup — both apps send credentials as URL query parameters, and the
  error-sanitization helper wasn't stripping the request URL from that specific error variant
  (#421).
- Fix `error_policy` publishing raw Kubernetes API error text (RBAC denial detail, exec-auth
  credential-plugin failures, kubeconfig paths) into the tenant-visible reconciliation-failure
  Warning Event and several status Condition messages instead of a sanitized summary. The
  admission webhook's duplicate-instance rejection message — the one other tenant-facing caller
  of the sanitizer — is now routed through a stricter summary that never passes through the
  underlying error's raw text, closing a gap where a non-API-server failure (auth, transport,
  kubeconfig) could still leak past the #422 fix (#428, #429, #430).
- Fix ~31 remaining call sites across backup/restore, Prowlarr/Overseerr/Bazarr/Maintainerr sync,
  and Subgen-Jellyfin sync using the log-only error summary (safe for logs, not for tenants)
  instead of the stricter tenant-safe one wherever the result reaches a status Condition or
  `status.backupStatus.lastBackupResult`, and several places interpolating an upstream API
  client error's raw text instead of its sanitized summary — same failure class as #428/#429/#430,
  found while sweeping the rest of the controller for the same pattern (#437, #438).
- Make the tenant-safe guarantee compile-time enforced instead of convention: the
  `result_to_condition` helper now accepts only a `TenantSafeMessage` (or a type that converts
  into one through an explicit sanitizer), so a raw `kube::Error`, upstream API error, or
  secret-read error cannot be passed where a tenant-visible Condition message is produced
  without an explicit, reviewable sanitization step (#443).

## [1.2.3] - 2026-07-07

### Fixed

- Fix webhook rejecting valid Lidarr `appConfig` sections. The `validate_app_config_match` check was missing a `Lidarr` variant arm, so any Lidarr `ServarrApp` with `spec.appConfig.lidarr` set was always rejected at admission (#301).

## [1.2.2] - 2026-07-07

- Skip CRD publish when the CRD is unchanged.

## [1.2.1] - 2026-07-07

### Fixed

- Fix lidarr-youtube-downloader sidecar missing volume mounts (#293).

## [1.2.0] - 2026-07-07

### Added

- Add Plex sync to Maintainerr. Set `maintainerrSync.plexTokenSecret` to the name of a
  Secret containing a `plex-token` key (a plex.tv auth token); the operator discovers the
  in-cluster Plex `ServarrApp` and configures its hostname/port and auth token in
  Maintainerr automatically (#151).
- Add Lidarr YouTube Downloader sidecar support. Set `spec.appConfig.lidarr.youtubeDownloader`
  on a Lidarr `ServarrApp` to deploy the companion container alongside Lidarr. Supports
  `image`, `lidarrDbPath`, `lidarrMusicPath`, `ytCookiesFile`, `matchThreshold`, and
  `blacklistKeywords` configuration (#213).

### Changed

- Decouple CRD Helm chart (`servarr-crds`) version from the operator chart. The CRD
  chart version now only bumps when CRD files actually change (schema, validation rules,
  new fields). Bump `charts/servarr-crds/Chart.yaml`'s `version` field manually as
  needed; the app chart continues to bump on every release as before (#162).
- Update default Sonarr image to `4.0.18` (from `4.0.17`).
- Update default Jackett image to `0.24.2140` (from `0.24.2116`), rolling up upstream
  indexer-definition updates.
- Update default Subgen image to `2026.06.5` (from `2026.06.3`).

### Fixed

- Fix Maintainerr sync silently masking Kubernetes API errors (e.g. failing to read the
  Plex token secret). The operator now surfaces these errors as warnings instead of
  retrying silently (#265).
- Fix panic in resource builders (`pvc`, `networkpolicy`, `service`, `deployment`) when app defaults are missing for unknown app types. Builders now log the error and return a safe fallback instead of crashing (#267).
- Fix `maybe_run_backup` silently skipping backups when app defaults fail to load. Operator now logs a warning with the error context (#268).
- Fix default liveness probe (`timeout_seconds: 1`, `failure_threshold: 3`) being too
  aggressive for .NET-based *arr apps (Sonarr, Radarr, Lidarr). Brief HTTP unresponsiveness
  during RSS syncs, library scans, or GC pauses could trip 3 consecutive 1s-timeout failures
  in 30s and get the pod SIGKILLed even though it was healthy. Raised to `timeout_seconds: 5`,
  `failure_threshold: 5` (~50s grace). Override via `probes:` on the ServarrApp CR if you need
  different values (#173).
- Fix Maintainerr sync silently masking Sonarr/Radarr API list failures as "no servers
  registered", which caused duplicate server registrations on retry instead of a visible
  reconcile error. The operator now propagates these API errors so the controller retries
  with backoff instead of silently proceeding with a stale empty list (#199).
- Fix Maintainerr `DATA_DIR` not being wired to the config volume mount path. The operator
  now auto-injects `DATA_DIR` for Maintainerr equal to the `config` volume's `mountPath`
  (defaulting to `/opt/data`). Previously, users who mounted their PVC at `/config`
  (following the convention for other apps) would see a fresh empty database on every
  restart because Maintainerr reads from `DATA_DIR`, not `/config`. **Migration:** if your
  CR has `mountPath: /config` for the Maintainerr config volume, change it to
  `mountPath: /opt/data`; the files on the PVC do not need to move. You can also keep
  `mountPath: /config` and add `DATA_DIR: /config` to `spec.env` as an alternative.
- Fix Transmission ConfigMap silently producing empty settings when serialization fails (now logs a warning instead) (#269).

### Security

- Redact credential-bearing API error response bodies in Maintainerr sync logs. If
  Maintainerr ever echoes submitted credentials (API keys, plex.tv tokens) in a
  validation error message, those credentials are no longer logged verbatim in operator
  pod logs (#255).
- Add RFC 1123 label pattern and maxLength validation to `serviceName` CRD fields
  (`ServarrAppSpec`, `StackApp`, `Split4kOverrides`), preventing arbitrary strings
  from being forwarded as hostnames to downstream integrations (#256).

## [1.1.1] - 2026-07-01

### Changed

- Update default Sonarr image to `4.0.17` (from `4.0.16`).
- Update default Radarr image to `5.28.0` (from `5.27.0`).
- Update default Prowlarr image to `2.1.5.5019` (from `2.1.4.4941`).
- Update default Jackett image to `0.24.2116` (from `0.24.2050`).
- Update default Subgen image to `2026.06.3` (from `2026.06.1`).

## [1.1.0] - 2026-06-24

### Added

- Add `MediaStack` CRD for declarative multi-app deployment. Define a full media
  stack (Sonarr, Radarr, Lidarr, Prowlarr, Transmission, Jellyfin, etc.) as a single
  resource with stack-wide defaults (persistence, resources, networking) and
  per-app overrides.
- Add "Split 4K" support: `split4k: true` on a `StackApp` (Sonarr/Radarr only)
  automatically creates paired standard and 4K instances with independent root
  folders and quality profiles.
- Add automated backup/restore for Servarr v3 apps (Sonarr, Radarr, Lidarr,
  Prowlarr) via their native backup API, with configurable schedule and retention.
- Add SSH bastion app type for secure remote access to the media stack.

### Changed

- Restructure CRD versioning: `servarr-crds` chart now versions independently.
- Improve Prowlarr sync reliability with retry logic for transient API failures.

### Fixed

- Fix NFS volume mount ordering causing intermittent mount failures on pod restart.
- Fix GPU scheduling toleration not being applied to Deployment pod template.
- Fix backup schedule validation accepting invalid cron expressions.

## [1.0.3] - 2026-06-21

### Fixed

- Fix admission webhook rejecting valid `MediaStack` resources with `split4k`
  enabled due to a schema validation ordering bug.
- Fix Jellyfin startup wizard automation not completing library scan configuration
  on slow storage backends.
- Fix NetworkPolicy egress rules blocking DNS resolution in some CNI configurations.
- Fix resource requests/limits not being applied when only one of the two was
  specified in the CR spec.

## [1.0.2] - 2026-06-21

### Fixed

- Fix CRD chart publish workflow using the wrong version tag, causing a mismatch
  between the operator chart and CRD chart on install.

## [1.0.1] - 2026-06-18

### Changed

- Tighten default NetworkPolicy egress rules to explicitly allow only DNS,
  Kubernetes API server, and observability (OTLP) traffic.

### Fixed

- Fix Prowlarr indexer sync not retrying after a transient 5xx from a newly
  registered Sonarr/Radarr instance.

## [1.0.0] - 2026-06-18

### Added

- Initial release. Kubernetes operator for Sonarr, Radarr, Lidarr, Prowlarr,
  Transmission, SABnzbd, Jellyfin, Plex, Tautulli, Overseerr, Maintainerr, Bazarr,
  Subgen, and SSH bastion apps via the `ServarrApp` CRD.
- Add resource builders for Deployment, Service, PVC, NetworkPolicy, HTTPRoute,
  TCPRoute, and cert-manager Certificate.
- Add admission webhook for spec validation (app-type-specific config, duplicate
  instance detection, mount-path collisions).
- Add Prowlarr cross-app sync, Bazarr sync, Subgen-Jellyfin sync, Maintainerr sync.
- Add `servarrctl` CLI for local development: apply/delete/status for apps,
  backups, and managed apps/stacks, plus structured JSON logging.
- Add namespace-scoped and cluster-wide (`watchAllNamespaces`) operation, a
  Secret watcher for timely credential rotation, and a `crd` subcommand that
  prints CRD YAML.
- Add release automation: `cargo-release` + Keep a Changelog, with the
  multi-arch container image and Helm charts (CRDs + operator) published to GHCR
  on each `v*` tag.

[2.0.0]: https://github.com/phaedrus1992/servarr-operator/compare/v1.4.1...v2.0.0
[1.4.1]: https://github.com/phaedrus1992/servarr-operator/compare/v1.4.0...v1.4.1
[1.4.0]: https://github.com/phaedrus1992/servarr-operator/compare/v1.3.1...v1.4.0
[1.3.1]: https://github.com/phaedrus1992/servarr-operator/compare/v1.3.0...v1.3.1
[1.3.0]: https://github.com/phaedrus1992/servarr-operator/compare/v1.2.3...v1.3.0
[1.2.3]: https://github.com/phaedrus1992/servarr-operator/compare/v1.2.2...v1.2.3
[1.2.2]: https://github.com/phaedrus1992/servarr-operator/compare/v1.2.1...v1.2.2
[1.2.1]: https://github.com/phaedrus1992/servarr-operator/compare/v1.2.0...v1.2.1
[1.2.0]: https://github.com/phaedrus1992/servarr-operator/compare/v1.1.1...v1.2.0
[1.1.1]: https://github.com/phaedrus1992/servarr-operator/compare/v1.1.0...v1.1.1
[1.1.0]: https://github.com/phaedrus1992/servarr-operator/compare/v1.0.3...v1.1.0
[1.0.3]: https://github.com/phaedrus1992/servarr-operator/compare/v1.0.2...v1.0.3
[1.0.2]: https://github.com/phaedrus1992/servarr-operator/compare/v1.0.1...v1.0.2
[1.0.1]: https://github.com/phaedrus1992/servarr-operator/compare/v1.0.0...v1.0.1
[1.0.0]: https://github.com/phaedrus1992/servarr-operator/compare/50a4a1eb98121d552a37ba8dcf6f38043478d8d5...v1.0.0
