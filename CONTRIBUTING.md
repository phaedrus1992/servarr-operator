# Contributing

[docs/contributing.md](docs/contributing.md) has the development setup and the code layout.
These rules are the ones that are easy to miss.

- Branch from `main`, and target `main`.
  Fix a bug on `release/N.x` first when the bug also exists there.
- Do not squash merge. The forward-merge from a release branch to `main` needs the merge commits.
- Run `prek install` before the first commit. The hooks run on push.
- Run `cargo clippy --all-targets --all-features -- -D warnings` before a push.
  CI can use a newer toolchain than yours.
- Write each commit subject as `type(scope): subject`, because the changelog comes from it.
  Do not edit `CHANGELOG.md` or a version number. [RELEASING.md](RELEASING.md) lists the types.
- Run `prek install` again in an older clone, so that the `commit-msg` hook is installed.
- A change that a user can notice updates the docs in the same pull request.
