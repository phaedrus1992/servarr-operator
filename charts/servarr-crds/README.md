# servarr-crds

CRDs and webhook configuration for the Servarr Operator

`helm-docs` writes this file from `values.yaml`. Do not edit it by hand.

## Values

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| operatorNamespace | string | `""` | Namespace where the operator is installed (used for webhook service reference). REQUIRED when webhook.enabled=true — there is no default. |
| webhook.certIssuer | string | `"selfsigned-issuer"` | cert-manager issuer of the webhook TLS certificate |
| webhook.certIssuerKind | string | `"ClusterIssuer"` | Kind of the cert-manager issuer |
| webhook.enabled | bool | `true` | Register the validating webhook |
