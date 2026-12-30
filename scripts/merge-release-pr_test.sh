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
  "pr view") printf '%s\n' "$STUB_BODY" ;;
  "run list")
    if [[ -n "${STUB_LIST_FAILS_ONCE:-}" && ! -f "$STUB_LOG.failed" ]]; then
      : >"$STUB_LOG.failed"
      exit 1
    fi
    printf '%s\n' "$STUB_RUN"
    ;;
  "run watch") exit "${STUB_WATCH:-0}" ;;
  "pr checks") exit "${STUB_CHECKS:-0}" ;;
  "pr merge") exit "${STUB_MERGE:-0}" ;;
  api\ *) echo "${STUB_BASE_NOW}" ;;
  *) exit 99 ;;
esac
EOF
chmod +x "$work/gh"

git init -q -b main "$work/repo"
cd "$work/repo"
printf '{".": "1.0.0"}\n' >.release-please-manifest.json
git add -A
git commit -q -m "chore(main): release 1.0.0"
git tag v1.0.0
git commit -q --allow-empty -m "fix: keep the value"
base="$(git rev-parse HEAD)"

failures=0
release_pr='[{"number":7,"headRefOid":"abc123","isCrossRepository":false}]'
fork_pr='[{"number":8,"headRefOid":"bad999","isCrossRepository":true}]'

# run_case <name> <wanted exit> <wanted merge: yes|no> [VAR=value]...
run_case() {
  local name="$1" want="$2" merged="$3" got=0 saw=no
  shift 3
  : >"$work/log"
  rm -f "$work/log.failed"
  env PATH="$work:$PATH" STUB_LOG="$work/log" STUB_PRS="$release_pr" STUB_RUN=42 \
    STUB_BODY="* keep the value" STUB_BASE_NOW="$base" RUN_WAIT_TRIES=2 RUN_WAIT_SECONDS=0 \
    "$@" bash "$scripts/merge-release-pr.sh" main --expect-base "$base" ${FLAG:+"$FLAG"} \
    >"$work/out" 2>&1 || got=$?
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
if ! grep -q '^pr merge 7 --merge --match-head-commit abc123$' "$work/log"; then
  echo "FAIL: the merge does not name the checked head" >&2
  failures=$((failures + 1))
fi
run_case "a red CI run merges nothing and fails" 1 no STUB_WATCH=1
run_case "a red check merges nothing and fails" 1 no STUB_CHECKS=1
run_case "no CI run for the head fails" 1 no STUB_RUN=
run_case "one failed run list is retried" 0 yes STUB_LIST_FAILS_ONCE=1
run_case "a failed merge fails" 1 yes STUB_MERGE=1
run_case "a branch that moved fails" 1 no STUB_BASE_NOW=moved
FLAG=--moved-is-ok run_case "a branch that moved waits for the next run" 0 no STUB_BASE_NOW=moved
FLAG=--moved-is-ok run_case "a still branch merges with the flag" 0 yes
run_case "a commit that the changelog misses stops the merge" 1 no STUB_BODY="* other"

if ((failures > 0)); then
  echo "$failures test(s) failed" >&2
  exit 1
fi
echo "all merge-release-pr tests passed"
