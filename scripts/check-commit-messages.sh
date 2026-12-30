#!/usr/bin/env bash
# Refuses a commit message that release-please cannot read.
#
# Usage:
#   check-commit-messages.sh --range <base>..<head> [--forbid-breaking]
#   check-commit-messages.sh --file <msgfile> [--forbid-breaking]
#   check-commit-messages.sh --branch <name> [--before <sha>]
#
# --branch is the CI mode. It picks the range, and it forbids a breaking change
# on a release branch and on a branch that starts from one.
#
# Exit 0: each message is good. Exit 1: a message is bad. Exit 2: bad usage, or
# git cannot read the input.
set -euo pipefail

types='feat|fix|perf|build|image|refactor|test|docs|ci|chore|style|revert'
scope='(\([a-z0-9._/-]+\))?'
subject_re="^(${types})${scope}!?: .+"
breaking_re="^(${types})${scope}!: "
forbid=0
bad=0

die() {
  echo "check-commit-messages: $1" >&2
  exit 2
}

# check <label> <message>
check() {
  local label="$1" message="$2" subject
  subject="${message%%$'\n'*}"
  if [[ "$subject" == "Merge "* ]]; then
    return 0
  fi
  if [[ "$subject" != 'Revert "'* ]] && ! [[ "$subject" =~ $subject_re ]]; then
    echo "$label: \"$subject\" has no commit type. Write it as \"<type>: <text>\"," \
      "where <type> is one of ${types//|/, }." >&2
    bad=1
  fi
  # release-please takes a version from this footer.
  if grep -Eiq '^Release-As:' <<<"$message"; then
    echo "$label: \"$subject\" has a \"Release-As\" footer, which sets the version by hand." \
      "Remove the footer." >&2
    bad=1
  fi
  # A line at the end of the body counts as a further change, so each line counts.
  if ((forbid)) &&
    grep -Eq -e "$breaking_re" -e '^BREAKING[ -]CHANGE: ' <<<"$message"; then
    echo "$label: \"$subject\" is a breaking change, and a release branch cannot" \
      "release one. Make the change on main, or remove the \"!\" and the" \
      "\"BREAKING CHANGE\" footer." >&2
    bad=1
  fi
}

# check_revs <rev-list argument>...
check_revs() {
  local revs sha
  revs="$(git rev-list --no-merges "$@")" || die "git cannot list the commits of: $*"
  for sha in $revs; do
    check "${sha:0:12}" "$(git log -1 --format=%B "$sha")"
  done
}

check_file() {
  [[ -r "$1" ]] || die "cannot read the message file: $1"
  local message
  message="$(sed -e '/^# -* >8 -*$/,$d' -e '/^#/d' "$1" | sed -e '/./,$!d')"
  check "commit message" "$message"
}

is_long_lived() { [[ "$1" == main || "$1" == release/* ]]; }

long_lived_refs() {
  git for-each-ref --format='%(refname)' refs/remotes/origin/main \
    'refs/remotes/origin/release/*'
}

# The long-lived branch whose first-parent history HEAD left last. origin/main
# wins a tie, because git lists it first.
base_of_head() {
  local refs ref commit line
  refs="$(long_lived_refs)"
  line="$(git rev-list --first-parent HEAD)" || die "git cannot read HEAD"
  local -a histories=() names=()
  local history
  for ref in $refs; do
    history="$(git rev-list --first-parent "$ref")" || die "git cannot read $ref"
    names+=("$ref")
    histories+=("$history")
  done
  for commit in $line; do
    local i
    for i in "${!names[@]}"; do
      if [[ $'\n'"${histories[$i]}"$'\n' == *$'\n'"$commit"$'\n'* ]]; then
        echo "${names[$i]}"
        return 0
      fi
    done
  done
  return 1
}

check_branch() {
  local branch="$1" before="$2" base ref
  [[ "$branch" == release/* ]] && forbid=1
  # A manual run names no earlier head. A new branch names a head of zeros.
  before="${before:-HEAD^}"
  if is_long_lived "$branch" && git cat-file -e "${before}^{commit}" 2>/dev/null; then
    check_revs "${before}..HEAD"
    return 0
  fi
  if ! is_long_lived "$branch"; then
    base="$(base_of_head)" || die "no long-lived branch shares a commit with HEAD"
    [[ "$base" == refs/remotes/origin/release/* ]] && forbid=1
  fi
  # Only the commits that no other long-lived branch has.
  local -a exclude=()
  for ref in $(long_lived_refs); do
    [[ "$ref" == "refs/remotes/origin/$branch" ]] || exclude+=("^$ref")
  done
  check_revs HEAD "${exclude[@]+"${exclude[@]}"}"
}

mode=""
value=""
before=""
while (($# > 0)); do
  case "$1" in
  --range | --file | --branch)
    (($# > 1)) || die "$1 needs a value"
    mode="${1#--}"
    value="$2"
    shift 2
    ;;
  --before)
    (($# > 1)) || die "$1 needs a value"
    before="$2"
    shift 2
    ;;
  --forbid-breaking)
    forbid=1
    shift
    ;;
  *) die "unknown argument: $1" ;;
  esac
done

case "$mode" in
range) check_revs "$value" ;;
file) check_file "$value" ;;
branch) check_branch "$value" "$before" ;;
*) die "give --range, --file, or --branch" ;;
esac
exit "$bad"
