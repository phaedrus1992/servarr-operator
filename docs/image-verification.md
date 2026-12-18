# Image Verification

Every published operator image carries three supply-chain artifacts: a keyless cosign
signature, an SBOM, and a build provenance attestation. This page shows how to verify
them before you deploy.

The artifacts are produced by the `_Publish` workflow
(`.github/workflows/_publish.yaml`) on every release. The signature is created with
[cosign](https://github.com/sigstore/cosign) keyless signing, which binds the image to
the GitHub Actions workflow that built it through a short-lived OIDC certificate. No
long-lived signing key exists to steal.

---

## Prerequisites

Install the tools below. Version numbers move; the commands do not depend on a
specific release.

```sh
# cosign: signs and verifies images (Sigstore)
# crane:  reads image indexes and attestations (google/go-containerregistry)
go install github.com/sigstore/cosign/v3/cmd/cosign@latest
go install github.com/google/go-containerregistry/cmd/crane@latest
```

Or download the release binaries from each project's releases page.

---

## Verify the signature

The signature proves the image was built by this repository's publish workflow. Pin
the certificate identity and the OIDC issuer so a signature from any other workflow,
repository, or issuer is rejected.

```sh
cosign verify \
  --certificate-identity-regexp 'https://github\.com/phaedrus1992/servarr-operator/\.github/workflows/(release|_publish)\.yaml@.*' \
  --certificate-oidc-issuer 'https://token.actions.githubusercontent.com' \
  ghcr.io/phaedrus1992/servarr-operator:v1.5.0
```

Replace `v1.5.0` with the tag you deploy. The command prints the signed image digest
and the certificate details, then exits `0` when the signature is valid.

### What the identity pin means

The certificate identity is the workflow that ran, in the form
`https://github.com/<owner>/<repo>/.github/workflows/<file>@<ref>`. The regexp above
accepts only:

- the repository `phaedrus1992/servarr-operator`,
- the workflow file `release.yaml` (the caller) or `_publish.yaml` (the reusable
  workflow that signs), and
- any git ref.

A signature from a fork, a different workflow, or a different issuer fails this check.
To pin one exact release, replace the regexp with the full identity and use
`--certificate-identity` instead of `--certificate-identity-regexp`.

### Verify by digest

Tags move. The digest does not. To verify the exact bytes you pulled:

```sh
cosign verify \
  --certificate-identity-regexp 'https://github\.com/phaedrus1992/servarr-operator/\.github/workflows/(release|_publish)\.yaml@.*' \
  --certificate-oidc-issuer 'https://token.actions.githubusercontent.com' \
  ghcr.io/phaedrus1992/servarr-operator@sha256:<digest>
```

---

## Read the SBOM and provenance

The SBOM and the provenance attestation are both attached to the image index. The
signature you verified above covers the index, and the index references the
attestations, so a valid signature means the attestations are the ones the publish
workflow produced.

`crane manifest` prints any manifest by digest. First print the index to list the
attestation digests:

```sh
crane manifest ghcr.io/phaedrus1992/servarr-operator:v1.5.0 | jq '.manifests[] | {digest, mediaType}'
```

The index lists one manifest per platform plus the attestation manifests. The
attestations carry an in-toto media type. Fetch one by its digest:

```sh
crane manifest ghcr.io/phaedrus1992/servarr-operator@sha256:<attestation-digest> | jq .
```

The result is an in-toto statement. Its `predicateType` field names what it is:

- An SLSA provenance type — the build provenance. Its `predicate` records the
  build definition, the source repository, and the revision.
- An SPDX or CycloneDX type — the SBOM. Its `predicate` lists the image contents.

The image is distroless with a static binary, so the SBOM is small: it lists the base
image layers and the operator binary, not an OS package set.

---

## Scan for vulnerabilities

A scheduled scan runs Trivy against the published image every week
(`.github/workflows/image-scan.yaml`). A pull request also builds the image and scans
it before merge (`.github/workflows/ci.yaml`, `image-scan` job).

To scan the image yourself:

```sh
trivy image ghcr.io/phaedrus1992/servarr-operator:v1.5.0
```

The image is distroless with a static binary, so it carries no shell and no package
manager. A Trivy finding here means the pinned base image regressed or a dependency
change shipped a serious CVE.

---

## Why keyless signing

Keyless signing uses a short-lived certificate from the Sigstore Fulcio CA, bound to
the GitHub Actions OIDC token of the workflow that signed. There is no private key to
store, rotate, or leak. The trade is trust in the pin above: you accept that only this
repository's publish workflow can produce a valid signature, because the certificate
identity is pinned to it.
