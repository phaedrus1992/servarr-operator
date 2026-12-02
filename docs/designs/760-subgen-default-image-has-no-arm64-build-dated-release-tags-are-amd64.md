# Design: explicit Subgen CPU image on arm64

Issue: [#760](https://github.com/phaedrus1992/servarr-operator/issues/760) · v1.5.0

## Decision and existing behavior

Choose the issue's explicit per-app override approach. Preserve the compiled GPU-capable amd64 default. Do not implement node-architecture discovery or infer the eventual node from the operator's architecture: scheduling happens after image selection, and clusters may contain both architectures.

The current `image-defaults.toml` pin is `mccloud/subgen:2026.07.3`, port 9000, `/status` probe. `ImageSpec` already supports repository, tag, digest, and pullPolicy; `spec.scheduling.nodeSelector` already exists. No new CRD fields or image-selection precedence are required.

## User-facing contract

Document an arm64 CPU example with `spec.app: Subgen`, `spec.image.repository: mccloud/subgen`, `spec.image.tag: cpu`, and `spec.scheduling.nodeSelector: {kubernetes.io/arch: arm64}`. Set `pullPolicy: Always` if the example uses the mutable `cpu` tag. Prefer a tested multi-platform manifest digest through `spec.image.digest` for production; include the actual verified digest when publishing the example, never an invented digest or an amd64 child-manifest digest. Preserve existing explicit image/digest precedence.

On mixed clusters, document `kubernetes.io/arch: amd64` for the dated GPU image and require compatible GPU configuration separately. CPU mode must omit GPU requests and NVIDIA-specific selectors. A conflicting user selector is an error to explain, not something the operator should silently replace. The CPU image changes transcription performance and GPU availability; say so in the example.

## Scope and evidence

This is an image/example/documentation change, not a promise that an unconfigured default runs on arm64. Before publishing the example, inspect the actual registry manifest for `cpu`, record its digest and platform list, and run `/status` plus a small transcription on arm64. This is a release validation gate because registry tags move. The upstream rationale is recorded in [Subgen #81](https://github.com/McCloudS/subgen/issues/81); the issue's historical manifest observation is not proof of the current image.

## Acceptance

An arm64 smoke-test fixture explicitly selects the CPU image and reaches `/status`; amd64 keeps the existing GPU-capable default. Test rendered image selection for tag-only and digest override plus nodeSelector preservation using existing renderer tests. Publish concrete commands for manifest inspection and note that CPU mode does not exercise CUDA. No unrelated global switch to `cpu` or `latest` is included.
