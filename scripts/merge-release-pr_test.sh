#!/usr/bin/env bash
# Tests for merge-release-pr.sh and find-release-pr.sh, with a stub gh.
set -euo pipefail

scripts="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -r -f -- "$work"' EXIT
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid

cat >"$work/gh" <<'EOF'
#!/usr/bin/env bash
# The behavior comes from STUB_* variables. Each call goes to the log.
echo "$*" >>"$STUB_LOG"
case "$1 $2" in
  "pr list") printf '%s\n' "$STUB_PRS" ;;
  "run list")
    if [[ -n "${STUB_LIST_FAILS_ONCE:-}" && ! -f "$STUB_LOG.failed" ]]; then
      : >"$STUB_LOG.failed"
      exit 1
    fi
    printf '%s\n' "$STUB_RUN"
    ;;
  "run view") printf '%s\n' "$STUB_RESULT" ;;
  "pr merge") exit "${STUB_MERGE:-0}" ;;
  api\ *) echo "${STUB_BASE_NOW}" ;;
  *) exit 99 ;;
esac
EOF
chmod +x "$work/gh"

git init -q --bare -b main "$work/origin.git"
git clone -q "$work/origin.git" "$work/repo" 2>/dev/null
cd "$work/repo"
printf '{".": "1.0.0"}\n' >.release-please-manifest.json
git add -A
GIT_COMMITTER_DATE="@1000 +0000" git commit -q -m "chore(main): release 1.0.0"
git tag v1.0.0
git commit -q --allow-empty -m "docs: a page"
git commit -q --allow-empty -m "fix: keep the value"
base="$(git rev-parse HEAD)"
git push -q origin main main:release/1.x v1.0.0

head=abc123
maintenance_head=def456

failures=0
pr() { printf '[{"number":7,"headRefOid":"%s","isCrossRepository":false}]' "$1"; }
fork_pr='[{"number":8,"headRefOid":"bad999","isCrossRepository":true}]'

# run_case <name> <wanted exit> <wanted merge: yes|no> [VAR=value]...
run_case() {
  local name="$1" want="$2" merged="$3" got=0 saw=no
  shift 3
  : >"$work/log"
  rm -f "$work/log.failed"
  local flag=()
  [[ -z "${MOVED_IS_OK:-}" ]] || flag=(--moved-is-ok)
  env PATH="$work:$PATH" STUB_LOG="$work/log" STUB_PRS="$(pr "$head")" STUB_RUN=42 \
    STUB_RESULT=success STUB_BASE_NOW="$base" RUN_WAIT_TRIES=2 RUN_WAIT_SECONDS=0 \
    RUN_POLL_TRIES=2 RUN_POLL_SECONDS=0 "$@" \
    bash "$scripts/merge-release-pr.sh" "${BRANCH:-main}" --expect-base "$base" \
    "${flag[@]+"${flag[@]}"}" >"$work/out" 2>&1 || got=$?
  grep -q '^pr merge' "$work/log" && saw=yes
  if [[ "$got" != "$want" || "$saw" != "$merged" ]]; then
    echo "FAIL: $name: exit $got (want $want), merge $saw (want $merged)" >&2
    sed 's/^/    /' "$work/out" >&2
    failures=$((failures + 1))
  fi
}

run_case "no release PR passes and merges nothing" 0 no STUB_PRS='[]'
# release-please makes the tag after the checkout, so only origin has it.
git tag -d v1.0.0 >/dev/null
run_case "a tag that the clone lacks is fetched" 0 no STUB_PRS='[]'
GIT_COMMITTER_DATE="@500 +0000" git commit -q --allow-empty -m "image: an early bump"
tip="$base" base="$(git rev-parse HEAD)"
run_case "an early commit with no release PR gives a warning" 0 no STUB_PRS='[]'
grep -q "::warning::.*no release PR" "$work/out" || {
  echo "FAIL: no warning for an early commit with no release PR" >&2
  failures=$((failures + 1))
}
base="$tip"
git reset -q --hard "$tip"
run_case "a fork PR with the release branch name is not merged" 0 no STUB_PRS="$fork_pr"
run_case "a green release PR merges" 0 yes
if ! grep -q "^pr merge 7 --merge --match-head-commit $head\$" "$work/log"; then
  echo "FAIL: the merge does not name the checked head" >&2
  failures=$((failures + 1))
fi
run_case "a red CI run merges nothing and fails" 1 no STUB_RESULT=failure
run_case "a CI run that does not finish fails" 1 no STUB_RESULT=
run_case "no CI run for the head fails" 1 no STUB_RUN=
run_case "one failed run list is retried" 0 yes STUB_LIST_FAILS_ONCE=1
run_case "a failed merge fails" 1 yes STUB_MERGE=1
run_case "a branch that moved fails" 1 no STUB_BASE_NOW=moved
MOVED_IS_OK=1 run_case "a branch that moved waits for the next run" 0 no STUB_BASE_NOW=moved
MOVED_IS_OK=1 run_case "a branch that did not move merges with --moved-is-ok" 0 yes
BRANCH=release/1.x run_case "a release branch with no early commit merges" 0 yes \
  STUB_PRS="$(pr "$maintenance_head")"
# A commit dated before the release tag, on top of the branch.
GIT_COMMITTER_DATE="@500 +0000" git commit -q --allow-empty -m "fix: an early commit"
early="$(git rev-parse HEAD)"
saved="$base"
base="$early"
run_case "an early commit leaves the PR for a person" 1 no
grep -q "Check them, then merge #7 by hand" "$work/out" || {
  echo "FAIL: the output does not say to merge by hand" >&2
  failures=$((failures + 1))
}
base="$saved"
git tag -d v1.0.0 >/dev/null
git push -q origin :refs/tags/v1.0.0
run_case "a check that cannot run is not reported as an early commit" 1 no
grep -q "cannot check the commits" "$work/out" || {
  echo "FAIL: a missing tag does not read as a failed check" >&2
  failures=$((failures + 1))
}

if ((failures > 0)); then
  echo "$failures test(s) failed" >&2
  exit 1
fi
echo "all merge-release-pr tests passed"
