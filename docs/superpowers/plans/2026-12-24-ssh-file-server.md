# Read-only File Server and SSH Jump Host Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.
> Do not use superpowers:subagent-driven-development.
> Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A new `FileServer` app serves read-only per-user folders, and `SshBastion` becomes only a jump host.

**Architecture:** A project image holds `sshd`, `rsync`, and `rrsync`.
The operator writes one `sshd` settings file and mounts each listed folder for each user with `subPath` and `readOnly`.
The wrapper script and the non-shell modes are removed.

**Tech Stack:** Rust, kube-rs, OpenSSH, rsync, Alpine.

**Spec:** `docs/superpowers/specs/2026-12-24-ssh-file-server-design.md`

**Base:** `release/2.x`, milestone v2.0.0, issue #1060.

## Global Constraints

- A sync user can only read, and sees only the listed folders.
- A sync user cannot open a shell, forward a port, or make the server open a connection.
- No password logins on the file server.
- An upgrade MUST NOT give an existing user more access, except TCP forwarding for jump host users.
- The `mode` field stays in the schema. Only `shell` is accepted.
- The `rsync` and `rrsync` versions match.
- CRD YAML comes from `scripts/generate-crds.sh`.
- Docs and CHANGELOG change in the same PR. Do not edit the `Cargo.toml` version.

## Decisions this plan adds to the spec

| Decision | Reason |
| --- | --- |
| The project builds `images/file-server` | A pod with no egress cannot install `rsync` at start |
| `folders: [..]` plus `allFolders: true`, not `folders: all` | A CRD structural schema cannot hold "string or list" cleanly |
| `tcpForwarding` is removed, and forwarding is always on | Owner's choice on 2026-12-24 |
| Ports: `rsync` 2222, `sftp` 2223 | Two ports are required, and 2222 is the current SSH port |
| The SFTP `TCPRoute` uses `fileServer.sftpParentRefs` | Each route needs its own Gateway listener |

## Review Focus

1. A symlink in the library points at another user's folder: both ports refuse to follow it (Task 1).
2. A stored `rsync` user with the webhook off: no account and no key exist after the upgrade (Task 6).
3. A stored non-shell user with the webhook on: the resource can still be deleted (Task 6).
4. One user lists `tv` and `tv/Taskmaster`: the webhook refuses the overlap (Task 3).
5. `allFolders: true` on a resource with no library mounts: the pod starts and the user sees an empty folder (Task 4).

---

### Task 1: File server image and its access test

This task proves the design before any operator code. **If a test in Step 1 cannot pass, stop and ask the owner.**

**Files:**
- Create: `images/file-server/Dockerfile`, `images/file-server/10-users.sh`, `images/file-server/test.sh`
- Create: `.github/workflows/file-server-image.yaml`
- Modify: `.pre-commit-config.yaml` (hadolint covers the new Dockerfile)

**Interfaces:**
- Produces: image `ghcr.io/phaedrus1992/servarr-file-server`. It reads `SSH_USERS` (`name:uid:gid:shell` entries), keys in `/etc/authorized_keys/<name>`, and `/etc/ssh/sshd_config.d/10-servarr-files.conf`.

- [ ] **Step 1: Write `test.sh`**, which builds the image, starts it with two users and read-only binds, and asserts:

| Test | Expected |
| --- | --- |
| `alice` rsync pull on 2222 | the file arrives |
| `alice` rsync push, `--remove-source-files`, `..` path | refused |
| `alice` runs `id` on either port | refused |
| `alice` SFTP get on 2223 | the file arrives |
| `alice` SFTP put, delete, get outside the folder | refused |
| `alice` `-L` and `-R` port forwards | refused |
| a symlink `movies/x` to `/srv/users/bob/secret`, pulled with `-L` and `--copy-unsafe-links`, and read by SFTP | no content of `secret` arrives |
| password login | refused |
| user with no folder | logs in, sees an empty list |

- [ ] **Step 2:** Run `bash images/file-server/test.sh`. Expected: FAIL, no image.
- [ ] **Step 3:** Write the Dockerfile: `FROM quay.io/panubo/sshd:1.10.0@sha256:<current digest>`, then `apk add` of pinned `rsync` and `rrsync` at the same version.
  `10-users.sh` creates `/srv/users/<name>` for each `SSH_USERS` entry, owned by root, mode 0755.
  Confirm the hook directory that the base image runs.
- [ ] **Step 4:** Run `bash images/file-server/test.sh`. Expected: every row passes.
- [ ] **Step 5:** Add the workflow: test on each PR that touches `images/file-server/**`, publish multi-arch on a push to `release/*` and `main`, tag `1.10.0-r1`, pin actions to SHAs. Run `actionlint` and `zizmor`.
- [ ] **Step 6:** Commit `feat(file-server): add the read-only file server image`.

### Task 2: CRD types and app defaults

**Files:**
- Modify: `crates/servarr-crds/src/v1alpha1/{app_config.rs,spec.rs,types.rs,defaults/mod.rs}`, `image-defaults.toml`, `charts/servarr-operator/values.yaml`
- Modify: each exhaustive `AppType` match the compiler reports (for example `controller/download_loops/tagging.rs`)
- Test: `crates/servarr-crds/tests/defaults_tests.rs`

**Interfaces:**
- Produces:

```rust
pub struct FileServerConfig { pub users: Vec<FileUser>, pub sftp_parent_refs: Vec<GatewayParentRef> }
pub struct FileUser {
    pub name: String, pub uid: i64, pub gid: i64,
    pub public_keys: String, pub folders: Vec<String>, pub all_folders: bool,
}
AppType::FileServer   // "file-server", tier 0, RouteType::Tcp
AppConfig::FileServer(FileServerConfig)
```

Use the existing Gateway parent reference type for `sftp_parent_refs`.

- [ ] **Step 1:** Write `file_server_defaults_expose_two_ports_and_keep_host_keys`: ports are `rsync`/2222 and `sftp`/2223, and volumes are `host-keys` at `/etc/ssh/keys` (10Mi). Write `file_user_without_folders_has_none`: `folders` is empty and `all_folders` is false.
- [ ] **Step 2:** Run `cargo nextest run -p servarr-crds file_`. Expected: FAIL.
- [ ] **Step 3:** Add the types, the defaults, the `image-defaults.toml` section `[file-server]`, and run `scripts/sync-image-defaults.sh` and `scripts/generate-crds.sh`.
- [ ] **Step 4:** Run `cargo nextest run`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(crds): add the FileServer app type`.

### Task 3: Webhook checks for FileServer

**Files:**
- Create: `crates/servarr-operator/src/webhook/validation/file_server.rs` (tests in the same file)
- Modify: `webhook/validation.rs`

**Interfaces:**
- Consumes: Task 2 types.
- Produces: `pub(super) fn validate_file_server(spec: &ServarrAppSpec, errors: &mut Vec<String>)`

- [ ] **Step 1:** Write one test for each refusal:
  a bad user name, a duplicate name or uid, uid 0, a folder that is absolute or has an empty, `.`, or `..` segment, a first segment that names no library volume, `host-keys` as a folder, two folders of one user where one contains the other, and `folders` together with `allFolders`.
  Write `a_listed_subfolder_of_a_library_mount_is_accepted` for `tv/Taskmaster`.
- [ ] **Step 2:** Run `cargo nextest run -p servarr-operator file_server`. Expected: FAIL.
- [ ] **Step 3:** Implement. Move `is_valid_ssh_username` to a shared helper. Each error names the user, the folder, and the fix.
- [ ] **Step 4:** Run the same command. Expected: PASS.
- [ ] **Step 5:** Commit `feat(webhook): validate FileServer users and folders`.

### Task 4: Settings, mounts, and Secret builders

**Files:**
- Create: `crates/servarr-resources/src/file_server.rs`
- Modify: `deployment.rs`, `configmap.rs`, `secret.rs`, `lib.rs`, `crates/servarr-operator/src/controller.rs`, `crates/servarr-crds/src/v1alpha1/defaults/mod.rs` (reserved names)
- Test: `crates/servarr-resources/tests/file_server_builder_tests.rs`

`deployment.rs` is over the module budget, so it gets only calls into `file_server.rs`, and the net line count MUST NOT grow.

**Interfaces:**
- Produces:

```rust
pub(crate) fn sshd_conf(users: &[FileUser]) -> String;
pub(crate) fn folder_mounts(users: &[FileUser], library: &PersistenceSpec) -> Vec<VolumeMount>;
pub fn build_file_server_config(app: &ServarrApp) -> Option<ConfigMap>;
```

`library` is every PVC volume except `host-keys`, plus every NFS mount. NFS volume names are `nfs-<name>`.

- [ ] **Step 1:** Write the tests:
  - `each_user_gets_one_block_per_port`: the text holds `Match User alice LocalPort 2222` with `ForceCommand /usr/bin/rrsync -ro /srv/users/alice`, and `LocalPort 2223` with `ChrootDirectory /srv/users/alice` and `ForceCommand internal-sftp -R`.
  - `global_settings_deny_the_rest`: `PasswordAuthentication no`, `PermitRootLogin no`, `DisableForwarding yes`, `PermitTTY no`, `PermitUserRC no`, `AllowUsers` with exactly the listed names.
  - `each_folder_mount_is_read_only`: path `/srv/users/alice/tv/Taskmaster`, volume `nfs-tv`, subPath `Taskmaster`, `read_only: Some(true)`.
  - `all_folders_mounts_every_library_mount_but_not_host_keys`.
  - `all_folders_with_no_library_gives_no_mounts`.
  - `a_folder_change_changes_the_pod_template`.
- [ ] **Step 2:** Run `cargo nextest run -p servarr-resources file_server`. Expected: FAIL.
- [ ] **Step 3:** Implement. The library volumes are not mounted at their own `mount_path`. `SSH_USERS` uses `/bin/sh`, which `ForceCommand` needs. Add a checksum annotation of the settings to the pod template. Apply the ConfigMap in the controller before the Deployment.
- [ ] **Step 4:** Run `cargo nextest run`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(resources): build the FileServer pod`.

### Task 5: Network policy, routes, and MediaStack

**Files:**
- Modify: `networkpolicy.rs`, `tcproute.rs`, `crates/servarr-crds/src/v1alpha1/media_stack.rs`, `controller.rs` (apply a list of routes)
- Test: `crates/servarr-resources/tests/file_server_builder_tests.rs`, `crates/servarr-crds/tests/media_stack_tests.rs`

- [ ] **Step 1:** Write:
  `file_server_policy_has_no_egress`: `egress` is empty even with `custom_egress_rules` and `allow_internet_egress` set, and ingress allows 2222 and 2223 only.
  `file_server_gets_one_route_per_port`: `<name>` to 2222, `<name>-sftp` to 2223 only when `sftp_parent_refs` is not empty.
  `stack_nfs_goes_to_file_server_not_bastion`: the `movies`, `tv`, and `music` mounts.
- [ ] **Step 2:** Run `cargo nextest run file_server stack_nfs`. Expected: FAIL.
- [ ] **Step 3:** Implement. Remove the bastion NFS egress block and the bastion arm in `media_stack.rs`. The existing switch that turns the policy off still applies.
- [ ] **Step 4:** Run `cargo nextest run`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(resources): isolate and route the FileServer`.

### Task 6: Jump host only, and a safe upgrade

**Files:**
- Modify: `ssh_bastion.rs`, `deployment.rs`, `secret.rs`, `configmap.rs`, `pvc/mod.rs`, `app_config.rs`, `webhook/validation/ssh.rs`, `controller.rs`, `controller/status` code
- Delete: `restricted_rsync.sh`, `tests/rsync_harness/`, `tests/rsync_wrapper_tests.rs`, `tests/rsync_wrapper_option_tests.rs`
- Test: `tests/ssh_bastion_builder_tests.rs`, `ssh_tests.rs`

**Interfaces:**
- Produces: `pub fn shell_users(users: &[SshUser]) -> (Vec<&SshUser>, Vec<&str>)` (kept users, skipped names). Each builder that reads `users` reads this.

`SshMode` keeps all five variants, so that stored objects still load.

- [ ] **Step 1:** Write:
  `a_non_shell_user_gets_no_account_key_or_home`, for each of `sftp`, `scp`, `rsync`, `restricted-rsync`: the name is absent from `SSH_USERS`, the Secret, the mounts, and the PVCs.
  `webhook_refuses_each_mode_but_shell`, with "move this user to a FileServer" in the error.
  `an_update_that_only_removes_a_finalizer_is_allowed` for a stored `rsync` user.
  `status_names_each_skipped_user`: condition `SshUsersSkipped`, status `True`.
  `bastion_mounts_no_media`.
  `bastion_always_allows_tcp_forwarding`: `TCP_FORWARDING` is `true`, also for a stored `tcpForwarding: false`, and `GATEWAY_PORTS` stays unset by default.
- [ ] **Step 2:** Run `cargo nextest run ssh bastion skipped`. Expected: FAIL.
- [ ] **Step 3:** Implement. Remove `disable_sftp`, `sftp_chroot`, `restricted_rsync`, `tcp_forwarding`, and the `rsync` install. Set `TCP_FORWARDING` to `true`. Delete the old `restricted-rsync` ConfigMap in the controller, and ignore "not found".
- [ ] **Step 4:** Run `cargo nextest run` and `cargo hawk`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(ssh-bastion)!: keep only shell users`.

### Task 7: Docs, upgrade guide, and issues

**Files:**
- Create: `docs/upgrade-2.0.md`, `docs/examples/file-server.yaml`
- Modify: `README.md`, `docs/{configuration,installation,nfs-volumes,networking,troubleshooting,examples}.md`, `docs/examples/{ssh-bastion,kitchen-sink}.yaml`, `CHANGELOG.md`

- [ ] **Step 1:** Write the upgrade guide with the old and new YAML side by side. State that jump host users now always have TCP forwarding, also with a stored `tcpForwarding: false`. State two limits: a wrong `folders` path creates an empty folder in the library, and `NetworkPolicy` needs a plugin that enforces it.
- [ ] **Step 2:** Update the rest. Add the CHANGELOG entry with the breaking change.
- [ ] **Step 3:** Run `cargo nextest run` and the pre-push hooks. Expected: PASS.
- [ ] **Step 4:** Commit `docs: describe the FileServer and the 2.0 upgrade`.
- [ ] **Step 5:** On the cluster, apply a `FileServer` with an NFS library, run the Task 1 pull tests, and test that a pod cannot be reached on another port and cannot connect out. This needs the owner's go-ahead.
- [ ] **Step 6:** The PR closes #1060. After the merge, close #1061, #1063, #1064, and #1071. Recheck #1066 and #1068 against the new code.
