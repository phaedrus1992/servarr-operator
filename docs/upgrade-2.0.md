# Upgrading from 1.x to 2.0: SSH bastion and file server

2.0.0 splits the SSH bastion into two apps.

- `SshBastion` is only a jump host. Its users get a shell and can reach the internal network.
- `FileServer` is new. Its users sync files, read only the folders listed for them, and can do nothing else.

## Before you upgrade

1. Find each bastion user with a `mode` of `sftp`, `scp`, `rsync`, or `restricted-rsync`.
2. Write a `FileServer` resource for those users.
3. Move each Helm value under `node-feature-discovery` to `nfd`. The chart refuses the old key.
4. Annotate each namespace that a `namespaceScope` names from another namespace. See [Sync into another namespace](configuration.md#sync-into-another-namespace).
5. Check each Transmission app with no `adminCredentials`. It now refuses RPC clients outside `10.*`, `172.*`, and `192.168.*`. Set `adminCredentials`, or set `WHITELIST` in `env`. See [transmission](configuration.md#appconfig).
6. Upgrade `servarr-crds` first, then the operator. See [Installation: Upgrading](installation.md#upgrading).

## What happens to each user

| Stored `mode` | After the upgrade |
| --- | --- |
| `shell` | Keeps the account, the key, and the `~/.ssh` claim. TCP forwarding is now on. |
| `sftp`, `scp`, `rsync`, `restricted-rsync` | Gets no account and no key. The status condition `SshUsersSkipped` names the user. |

The webhook refuses a create or an update that holds one of those modes.

**TCP forwarding is now always on for jump host users**, also for a resource that has `tcpForwarding: false`.
The `tcpForwarding` setting is removed.
`disableSftp` and `sftpChroot` are removed too.
`restrictedRsync` stays in the schema, and the 2.0 operator ignores it.
A 1.x operator still reads it, so it keeps its path limit after you install the new CRDs.
Remove `restrictedRsync` only after the 2.0 operator runs.
Before you go back to 1.x, delete each `FileServer`, because 1.x cannot read one.
`gatewayPorts` stays off unless you set it.

## Old and new configuration

Old, one resource:

```yaml
spec:
  app: SshBastion
  appConfig:
    sshBastion:
      users:
        - name: admin
          uid: 1000
          gid: 1000
          mode: shell
          publicKeys: ssh-ed25519 AAAA... admin
        - name: backup
          uid: 1001
          gid: 1001
          mode: restricted-rsync
          restrictedRsync:
            allowedPaths: [/movies, /tv/Taskmaster]
          publicKeys: ssh-ed25519 AAAA... backup
```

New, two resources:

```yaml
spec:
  app: SshBastion
  appConfig:
    sshBastion:
      users:
        - name: admin
          uid: 1000
          gid: 1000
          publicKeys: ssh-ed25519 AAAA... admin
---
spec:
  app: FileServer
  persistence:
    nfsMounts:
      - { name: movies, server: nas, path: /volume1/movies, mountPath: /movies }
      - { name: tv, server: nas, path: /volume1/tv, mountPath: /tv }
  appConfig:
    fileServer:
      users:
        - name: backup
          uid: 1001
          gid: 1001
          folders: [movies, tv/Taskmaster]
          publicKeys: ssh-ed25519 AAAA... backup
```

A folder starts with the name of a volume or NFS mount, not with its `mountPath`.

## New client commands

```bash
# rsync, on port 2222. The path is relative to the folder of the user.
rsync -av -e 'ssh -p 2222' backup@files.example.com:movies/ ./movies/

# SFTP, on port 2223.
sftp -P 2223 backup@files.example.com
```

Legacy `scp -O` is refused. Current `scp` clients use SFTP.
The file server has its own host key, so a client asks you to accept it once.

## Limits to know

- A folder path that does not exist on the volume is created there, empty, by the kubelet. Check the spelling of each entry in `folders`.
- When the volume refuses that write, such as a read-only NFS export, the pod does not start.
- A `MediaStack` no longer adds its NFS library mounts to the SSH bastion. It adds them to the `FileServer`.
- A sync user needs a `uid` of 1000 or above, not 65534.
- The file server has a `NetworkPolicy` that allows its two ports in and nothing out. It has an effect only when the network plugin of the cluster enforces `NetworkPolicy`. `networkPolicy: false` removes it.

## Routes

With a Gateway, `gateway.parentRefs` serves the rsync port.
Set `appConfig.fileServer.sftpParentRefs` to a second TCP listener to route the SFTP port.
