# Contributing

## Development Setup

```bash
git clone https://github.com/phaedrus1992/servarr-operator
cd servarr-operator
cargo build
cargo test
```

Pre-commit hooks are managed with [prek](https://github.com/nickel-lang/prek). Install once:

```bash
prek install
```

The hooks run `cargo fmt`, `actionlint`, `zizmor`, `helm lint`, `cargo clippy`, `cargo test`, and
`cargo hawk` (dead/unnecessary-pub lint) on every commit.

`cargo hawk` needs [cargo-hawk](https://github.com/astral-sh/hawk), which hooks compiler
internals and pins itself to whatever toolchain is active at install time (see
`rust-toolchain.toml`), so it also needs the `rustc-dev` and `llvm-tools-preview` components.
Install it once:

```bash
rustup component add rustc-dev llvm-tools-preview
RUSTC_BOOTSTRAP=1 cargo install --locked cargo-hawk
```

Deliberately unpinned — cargo-hawk hooks unstable rustc-internal APIs, so a binary built against
one toolchain often won't even compile against the next. Reinstall it after a `rust-toolchain.toml`
bump if `cargo hawk` starts failing to build.

`RUSTC_BOOTSTRAP=1` only scopes to that one install command — it does not affect `cargo build`,
`cargo test`, or any other command in your shell. The hook currently runs non-blocking (`-W`, not
`-D`); see #568/#569 for the tracked follow-up on tightening the findings it reports today.

## CI Jobs

`.github/workflows/ci.yaml` runs on every push and every pull request.
No commit-message or PR-title flag changes what runs.
Every job runs each time: `fmt`, `actionlint`, `zizmor`, `pre-commit-config-lint`, `helm-lint`, `image-defaults-sync`, `clippy`, `hawk`, `deny`, `smoke-test`, `semgrep`, `shear`, and `test`.

The release pipeline is separate.
`.github/workflows/release.yaml` runs on `v*` tags.
It calls `_ci.yaml`, which runs the tests and builds the multi-arch binaries (amd64 and arm64), and then calls `_publish.yaml`.

## Coverage Gates

CI enforces two coverage gates. Both read one `cargo llvm-cov` JSON report, so coverage is
measured once per run.

| Gate | File | What it does |
|------|------|--------------|
| Aggregate | `.coverage-threshold` | Workspace line coverage must reach this percent. |
| Per file | `.coverage-floors` | Each file's line coverage must reach its own floor. |

The aggregate gate on its own can pass while one module sits far below the line and another
sits near 100%. The per-file floors catch that.

Run both gates locally:

```bash
mkdir -p .tmp
cargo llvm-cov --workspace --json --output-path .tmp/coverage.json
scripts/check-coverage.sh .tmp/coverage.json
```

The same run also writes an lcov report. `cargo llvm-cov` cannot write JSON and lcov in one
command, so CI and the pre-push hook export `.tmp/lcov.info` from the profile data of the JSON run:

```bash
cargo llvm-cov report --lcov --output-path .tmp/lcov.info
```

CI uploads both files as the `coverage-<os>` artifact. Tools that read lcov, such as Codecov,
`diff-cover`, and the `crap-score` skill, use `.tmp/lcov.info` and need no second coverage run.

On macOS, `cargo llvm-cov` finds Homebrew's `llvm-profdata`, which is newer than the Rust
profiler. It then fails with `raw profile version mismatch`. Point it at the toolchain's own
copy instead:

```bash
B="$HOME/.rustup/toolchains/$(rustc -vV | awk '/host/{print $2}')/lib/rustlib/$(rustc -vV | awk '/host/{print $2}')/bin"
LLVM_COV="$B/llvm-cov" LLVM_PROFDATA="$B/llvm-profdata" cargo llvm-cov --workspace --json --output-path .tmp/coverage.json
```

The variable names are `LLVM_COV` and `LLVM_PROFDATA`. Setting `PATH` does not work.

### Working with the floors

- A file with no entry of its own uses the `*` floor. A new module added without tests fails
  the gate rather than passing unnoticed.
- Each floor sits a couple of points below where the file measured when it was written, so a
  refactor that moves a line or two does not fail the build.
- The script reports files that sit well above their floor. Raise those floors deliberately.
- The floors come from the Linux CI runner. A macOS run counts a different number of lines in
  many files, so a local percent can differ from CI by a few points. Take a new floor from the
  `coverage-Linux` artifact of a CI run, not from a local run.
- A path listed twice in `.coverage-floors` fails the gate.
- **Never lower a floor to make CI pass.** Add the missing tests instead.
- `main.rs` and `telemetry.rs` carry honest low floors. They are process wiring and are hard
  to unit-test. They stay in the report rather than being excluded, because dropping a file
  from the denominator raises the number by measuring less code.

## Running the Smoke Test Locally

The smoke test requires Docker, `kubectl`, and `helm`. It runs against any reachable cluster
(Docker Desktop, `kind`, `k3d`, Rancher Desktop) and builds the operator image via the repo's own
`Dockerfile`, so it always produces a binary matching the container's OS/arch regardless of your
host machine:

```bash
kind create cluster
scripts/smoke-test-local.sh
```

This is the same script CI runs on every push (`smoke-test` job in `.github/workflows/ci.yaml`).
It is not part of the pre-push hook — it needs Docker and a local cluster, and takes several
minutes, so CI is the gate on `main`, where it's a required check. `release/N.x` branches don't
enforce required checks yet (#770), so run it by hand before pushing a fix branch that targets
one:

```bash
pre-commit run --hook-stage manual smoke-test
```

Pass `--namespace NAME` for a fixed namespace, or `--keep` to leave the namespace up for
debugging instead of deleting it on exit.
