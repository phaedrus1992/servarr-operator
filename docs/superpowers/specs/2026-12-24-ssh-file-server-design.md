# Design: a read-only file server and a separate SSH jump host

Status: approved on 2026-12-24, implemented in #1060.
Target release: 2.0.0.
Related: #1060.

## Intent

The SSH bastion serves two groups of people with very different trust.

- People who want their own copy of the media that Plex serves. They sync files and need nothing else.
- People who cannot use a VPN and need to reach the internal network through SSH.

Today one server and one hand-written wrapper script serve both, and the access modes do not all enforce what their names say.
This design gives each group its own server, so that a mistake in one setting cannot give a sync user a way into the network.

## Goals

- A sync user can only read.
- A sync user sees only the folders that the configuration lists for that user.
- A sync user cannot open a shell, forward a port, or make the server open a connection.
- A jump host user gets a shell and can reach the internal network.
- `sshd` and the kernel enforce the limits, not code of this project that reads a client command.

## Non-goals

- Uploads of any kind.
- `scp` as a named protocol. Current `scp` clients use SFTP, and legacy `scp -O` is refused.
- Password logins on the file server.

## Anti-goals

- An upgrade that gives any existing user more access than before.
  The one exception is TCP forwarding for jump host users, which the owner chose on 2026-12-24.

## Approaches

| Approach | Trade-off | Result |
| --- | --- | --- |
| One server, limits from `sshd` and read-only mounts | One service, but sync users and the jump host share a server | Rejected: sync users are outsiders |
| Keep the wrapper script and add the missing limits | Smallest change, but the project keeps its own parser for untrusted input | Rejected |
| Two servers | A second service and two file ports, with the strongest separation | Chosen |

## Configuration

This shape was agreed in discussion.
The field names and the split into two app types are proposals.

```yaml
# A new FileServer app type.
fileServer:
  users:
    - name: alice
      publicKeys: ssh-ed25519 AAAA...
      folders: [movies, tv/Taskmaster]
    - name: bob
      publicKeys: ssh-ed25519 AAAA...
      allFolders: true
# The SshBastion app type, as a jump host.
sshBastion:
  users:
    - name: ranger
      publicKeys: ssh-ed25519 AAAA...
```

The library of the file server is its own `persistence` volumes and NFS mounts.
A folder is the name of one of them, with an optional path below it.
`all` means every library mount.
A user with no `folders` sees nothing.

## File server

The pod mounts each listed folder again for each user, below `/srv/users/<user>/`, with `subPath` and `readOnly`.
The kernel then refuses every write, and the list of mounts is the only per-user limit.

The server listens on two ports.

| Port | Protocol | `sshd` settings for each user |
| --- | --- | --- |
| rsync | `rsync` | `ForceCommand /usr/bin/rrsync -ro /srv/users/<user>` |
| SFTP | SFTP | `ChrootDirectory /srv/users/<user>` and `ForceCommand internal-sftp -R` |

Both ports set `DisableForwarding yes` and `PermitTTY no`.
One port cannot do both, because the locked folder of the SFTP port has no `rsync` in it.

A `NetworkPolicy` allows the two ports in and allows no traffic out.

The project wrapper script, the `restricted-rsync` mode, and `allowedPaths` are removed.
A change to the `folders` list restarts the pod.

## Jump host

The `SshBastion` app type stays and becomes only the jump host.
It mounts no media.
Its users get a shell, with TCP forwarding on.
The `tcpForwarding` setting is removed, so a stored `false` has no effect after the upgrade.
The upgrade guide MUST say this.
Gateway ports stay off by default.

## Upgrade

The custom resource schema drops unknown fields without an error.
If 2.0.0 removed the `mode` field, a stored `rsync` user would become a jump host user with a shell and port forwards.

- The `mode` field MUST stay in the schema.
- The webhook MUST refuse each value except `shell`.
- The builder MUST NOT create a user whose stored `mode` is not `shell`, because the webhook can be off.
- The status of the resource MUST name each user that was left out, and MUST say to move that user to a `FileServer`.

`disableSftp`, `sftpChroot`, and `restrictedRsync` are removed from the jump host.
The upgrade guide MUST show the old configuration next to the new one.

## Tested on `quay.io/panubo/sshd:1.10.0`

A throwaway container with read-only bind mounts gave these results.

- `rrsync -ro` reads the folder of the user, and refuses `--remove-source-files`, a `..` path, and a shell command.
- The SFTP port reads the folder of the user, and refuses a delete and a file outside the folder.
- The `rsync` port refuses an SFTP session.
- `rrsync` 3.5.2 fails with the `rsync` 3.4.1 of the image. The operator MUST install matching versions.

## Items to check during the build

- `ChrootDirectory` needs each directory of the path to be owned by root and not writable by others. An `emptyDir` is writable by others by default.
- A `subPath` that does not exist makes the kubelet create it on the volume. A typo in `folders` then creates an empty folder in the library.
- A symlink in the library that points outside the folder of a user, on both ports.
- The `subPath` mounts on an NFS volume.
- `NetworkPolicy` enforcement on a real cluster. The home cluster runs `kube-router`, and no policy was tested.

## Left to the builder

- The default port numbers and the gateway routes.
- How host keys are stored for the two servers.
- The matching `rsync` and `rrsync` versions, and how the image gets them.

## Effect on open issues

The build makes the wrapper issues (#1061, #1063, #1064, #1071) obsolete.
Close each one only after the wrapper is removed.
