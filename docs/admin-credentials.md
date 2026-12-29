# Admin Credentials

The operator can configure admin accounts for apps declaratively by referencing a Kubernetes
Secret containing the desired username and password. When the Secret is rotated, the operator
automatically propagates the new credentials without manual intervention.

---

## Creating the Secret

The Secret must have `username` and `password` keys. The operator reads but never creates or
modifies it — lifecycle is entirely under your control.

### With kubectl

```sh
kubectl create secret generic media-admin \
  --namespace servarr-system \
  --from-literal=username=admin \
  --from-literal=password=changeme
```

To use a password from a file (avoids shell history exposure):

```sh
kubectl create secret generic media-admin \
  --namespace servarr-system \
  --from-literal=username=admin \
  --from-file=password=/path/to/password.txt
```

### As a YAML manifest

If you prefer to manage secrets declaratively, use `stringData` so the values are not
base64-encoded in source:

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: media-admin
  namespace: servarr-system
stringData:
  username: admin
  password: changeme
```

Apply it with `kubectl apply -f secret.yaml`. For production use, consider sealing the
manifest with [Sealed Secrets](https://github.com/bitnami-labs/sealed-secrets) or storing
it in an external secrets manager (e.g. External Secrets Operator with Vault or AWS Secrets
Manager) rather than committing plaintext values.

### Verifying the Secret

```sh
kubectl get secret media-admin -n servarr-system
kubectl get secret media-admin -n servarr-system \
  -o jsonpath='{.data.username}' | base64 -d
```

---

## Configuring Credentials

Set `adminCredentials` on a `ServarrApp` or in the `defaults` / per-app block of a `MediaStack`.

### ServarrApp

```yaml
apiVersion: servarr.dev/v1alpha1
kind: ServarrApp
metadata:
  name: sonarr
spec:
  app: Sonarr
  adminCredentials:
    secretName: media-admin
```

### MediaStack — global defaults

```yaml
spec:
  defaults:
    adminCredentials:
      secretName: media-admin
  apps:
    - app: Sonarr    # inherits from defaults
    - app: Radarr    # inherits from defaults
```

### MediaStack — per-app override

```yaml
spec:
  defaults:
    adminCredentials:
      secretName: media-admin
  apps:
    - app: Sonarr
    - app: Radarr
      adminCredentials:
        secretName: radarr-admin   # overrides defaults for Radarr only
```

When `split4k: true` is set on a Sonarr or Radarr app, both the standard and the
4K child instances inherit the same `adminCredentials` from the StackApp entry.

---

## How Credentials Are Applied

The mechanism varies by app type.

### Servarr v3 apps (Sonarr, Radarr, Lidarr, Prowlarr)

Credentials are injected as environment variables in the Deployment, using the double-underscore
override pattern native to these apps:

| Env var | Source |
|---------|--------|
| `{APP}__AUTH__USERNAME` | `secret.username` |
| `{APP}__AUTH__PASSWORD` | `secret.password` |
| `{APP}__AUTH__METHOD`   | `Forms` (hardcoded) |

When the Secret is rotated, the operator computes a SHA-256 checksum of the credentials and
writes it as a pod template annotation (`servarr.dev/admin-credentials-checksum`). The changed
annotation replaces the pod, with a short break, which causes the app to restart and pick up the new
`secretKeyRef` values.

### API-configured apps

For apps that expose credential management through their API, the operator makes a live API call
on each reconcile cycle. This means credentials are applied immediately after the app becomes
healthy, and re-applied on every reconcile.

| App | Mechanism |
|-----|-----------|
| SABnzbd | `GET /api?mode=set_config&section=misc&keyword=username/password` |
| Transmission | `settings.json`, written at pod start. The operator checks the result through RPC |
| Jellyfin | Startup wizard (`POST /Startup/User`) on first run. After that, the operator logs in with the account, and changes nothing when the login works. A new password goes to `POST /Users/{id}/Password` with the old one, which the operator keeps in the `<app>-applied-admin` Secret. A new user name is not supported |
| Tautulli | An init container writes the user name and the password hash into `config.ini` at pod start. A changed Secret restarts the pod. The operator then checks the login with `POST /auth/signin` |
| Seerr | Not supported. Finish the setup in the web page of Seerr. The operator reports `AdminCredentialsConfigured=False` with reason `NotSupported` |
| Bazarr | Direct API call; the operator sends the plain password, and Bazarr hashes it. Bazarr changes some values before it stores them, so the operator refuses `true`, `false`, `None`, `null` and `undefined`, and a user name such as `007`, `+7` or `1_000`. After the write, the operator logs in with the account and reports a refused login. An `api-key` Secret that you make for Bazarr must hold visible ASCII characters with no space |

### Transmission password at rest

The operator does not write the Transmission admin password to `settings.json` in plaintext.
It reads `password` from your Secret and writes Transmission's salted form to a derived Secret named `<app>-rpc-password`.
The salted form is `{`, the hex SHA-1 of the password followed by the salt, and the salt.
The pod mounts `username` from your Secret and `password` from the derived Secret.
Transmission accepts the salted form as it is.
The operator keeps the salt while the password stays the same, so a reconcile does not change the derived Secret.
When you rotate the password, the operator writes a new salted form.
The pod picks up the new value when it restarts.
The derived Secret is owned by the `ServarrApp`, so Kubernetes deletes it with the app.

### Unsupported apps

| App | Reason |
|-----|--------|
| Plex | Authentication is managed through your plex.tv account — no local admin credential API exists |
| Maintainerr | Uses Plex authentication; no separate credential API |

For these apps, `adminCredentials` is accepted at the CRD level but has no effect at runtime.

---

## Secret Rotation

Rotating credentials requires only updating the Secret:

```sh
kubectl patch secret media-admin -n servarr-system \
  --patch='{"stringData":{"password":"newpassword"}}'
```

- **Servarr v3 apps and Tautulli** restart automatically when the checksum annotation changes. The old pod stops before the new one starts.
- **API-configured apps** pick up the new credentials on the next reconcile cycle (typically within seconds). After a successful login, the operator does not log in to Jellyfin or Tautulli again for an hour. After Jellyfin refuses a login, the operator also waits an hour. A changed Secret is checked at once.
- **Tautulli** needs an image that holds the `hashing_passwords` module. Without it the pod does not start, so that Tautulli never starts with no login. When the app mounts nothing at `/config`, the pod gets an empty volume there, and the login is written again at each pod start.
- **Jellyfin** keeps the last applied password, as plain text, in the `<app>-applied-admin` Secret. Delete that Secret if you remove `adminCredentials`.

---

## Status

After credentials are successfully configured, the `AdminCredentialsConfigured` condition on the
`ServarrApp` is set to `True`:

```sh
kubectl get servarrapp sonarr -n servarr-system \
  -o jsonpath='{.status.conditions[?(@.type=="AdminCredentialsConfigured")]}'
```

---

## Security Notes

- The operator never logs credential values.
- The operator does not create, own, or delete the credentials Secret; lifecycle is entirely under
  user control.
- Credential values are transmitted to apps over their service-internal network path only.
