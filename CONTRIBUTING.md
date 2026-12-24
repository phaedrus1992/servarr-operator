# Contributing

[docs/contributing.md](docs/contributing.md) has the development setup and the code layout.
These rules are the ones that are easy to miss.

- Work for the current major version branches from `release/2.x`, and its pull request targets that branch.
  Work for the next major version branches from `main`.
- Do not squash merge. The forward-merge from a release branch to `main` needs the merge commits.
- Run `prek install` before the first commit. The hooks run on push.
  In a clone that you set up before, run it again, because it did not install the push hook.
- Run `cargo clippy --all-targets --all-features -- -D warnings` before a push.
  CI can use a newer toolchain than yours.
- Write the `CHANGELOG.md` entry by hand.
  Do not edit the version in `Cargo.toml`, because `cargo release` owns it.
- A change that a user can notice updates the docs in the same pull request.
