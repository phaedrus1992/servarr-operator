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
git commit -q -m "chore(main): release 1.0.0"
git tag v1.0.0
git commit -q --allow-empty -m "docs: a page"
git commit -q --allow-empty -m "fix: keep the value"
base="$(git rev-parse HEAD)"
git push -q origin main main:release/1.x v1.0.0

# release_branch <base branch> <changelog bullet>: prints the head of a release PR branch.
release_branch() {
  git switch -q -C "release-please--branches--$1" main
  printf '{".": "1.0.1"}\n' >.release-please-manifest.json
  printf '# Changelog\n\n## [1.0.1](url) (2027-01-01)\n\n%s\n\n## [1.0.0]\n\n* a page\n' "$2" >CHANGELOG.md
  git add -A
  git commit -q -m "chore($1): release 1.0.1"
  git push -q -f origin HEAD
  git rev-parse HEAD
  git switch -q main
}
head="$(release_branch main "* keep the value ([abc](url))")"
maintenance_head="$(release_branch release/1.x "* keep the value ([abc](url))")"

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
BRANCH=release/1.x run_case "a release branch needs each type in the changelog" 1 no \
  STUB_PRS="$(pr "$maintenance_head")"
other="$(release_branch main "* another change")"
run_case "a commit that the changelog misses stops the merge" 1 no STUB_PRS="$(pr "$other")"
grep -q "misses the commits above" "$work/out" || {
  echo "FAIL: the output does not say that a commit is missed" >&2
  failures=$((failures + 1))
}
git tag -d v1.0.0 >/dev/null
run_case "a changelog that cannot be checked is not reported as missed" 1 no
grep -q "cannot check the changelog" "$work/out" || {
  echo "FAIL: a missing tag does not read as a failed check" >&2
  failures=$((failures + 1))
}

if ((failures > 0)); then
  echo "$failures test(s) failed" >&2
  exit 1
fi
echo "all merge-release-pr tests passed"
