# Design: Type-level public-surface audit for servarr-api/servarr-crds needs a reachability method beyond grep

Issue: [#651](https://github.com/phaedrus1992/servarr-operator/issues/651)

Target: v1.5.0 / `release/1.x`

Status: reviewed specification, 2026-12-01

## Scope and method

Audit type-level and constant exports of `servarr-api` and `servarr-crds`. Produce a checked-in report at `docs/architecture/public-surface-audit.md` with one row per candidate: qualified symbol, declaration location, visibility, consumers or exposed-signature path, feature/platform scope, classification, and evidence. The compiler is the verifier; textual search only discovers candidates. Do not build a new rustdoc-JSON analyzer for this bounded pass.

For each candidate, first inspect references and public interfaces. Keep types reachable through public function arguments/returns, fields, aliases, associated types, generic bounds, trait implementations, and reexports even when their identifier never appears in the consumer. Explicitly exercise `UpdateInfo` through `ServarrClient::updates()`, `MediaStackSpec` via resource field access, and condition constants as constant expressions. Include external `tests/` crates and doctests.

## Compiler probe contract

In an isolated disposable worktree at the recorded revision, narrow exactly one remaining candidate at a time to `pub(crate)` and run workspace checks for all targets with default features and all features. Also enable the `private_interfaces` and `private_bounds` lints as errors for the candidate crate; a type escaping through a public signature is not removable merely because ordinary compilation emits only a warning. Record diagnostic paths. Revert only that candidate edit before probing the next one; never run a destructive reset against the developer's working tree.

A passing probe means no break was found in the checked configuration; it does not prove no downstream or platform-specific consumer exists. Inspect cfg-gated exports and documented/publicly published APIs before classifying. Use `consumed`, `signature-exposed`, `intentionally-public`, `candidate-to-narrow`, or `unresolved`. Preserve unresolved symbols. Actual visibility changes should be a small separate diff with normal compatibility review.

## Acceptance

All audited exports appear exactly once, including nested constants. Each proposed narrowing has both compiler evidence and a public-interface review. Known false positives remain public with their real usage chain recorded. Run workspace tests and doctests for any final visibility edits. Include the commit, exact toolchain, commands/features/targets tested, and exclusions in the report so another implementer can reproduce it. Feed this report into #652 without claiming it alone proves a crate can be merged.
