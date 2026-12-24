#!/bin/bash
# Read-only rsync wrapper - enforces --sender and optionally restricts to allowed paths
set -Eeuo pipefail

# Allowed paths (empty = allow any path)
ALLOWED_PATHS=(
  __ALLOWED_PATHS__
)
# true for a restricted-rsync user, who gets nothing without an allowed path.
REQUIRE_ALLOWLIST=__REQUIRE_ALLOWLIST__

# Get the command string
# Under the ForceCommand of this user, SSH_ORIGINAL_COMMAND holds the request of the
# client, and "-c" holds only the path of this script.
# When used as a login shell only, SSH invokes: /path/to/shell -c "command"
if [[ -n "${SSH_ORIGINAL_COMMAND:-}" ]]; then
  CMD_STRING="$SSH_ORIGINAL_COMMAND"
elif [[ "${1:-}" == "-c" && -n "${2:-}" ]]; then
  CMD_STRING="$2"
else
  CMD_STRING=""
fi

log_reject() {
  logger -t restricted-rsync -p auth.warning "REJECTED: user=${USER:-unknown} reason=$1" ||
    echo "REJECTED: user=${USER:-unknown} reason=$1" >&2
  echo "Error: $1" >&2
  exit 1
}

if [[ "$REQUIRE_ALLOWLIST" == "true" && "${#ALLOWED_PATHS[@]}" -eq 0 ]]; then
  log_reject "No allowed paths are configured for this user"
fi

# Must be invoked with a command
if [[ -z "$CMD_STRING" ]]; then
  log_reject "Interactive sessions not allowed"
fi

# Parse the command string the way a login shell would, so that paths containing
# spaces and shell globs (e.g. "/media/Show Name/" or "/media/Season *") behave the
# same as an unrestricted rsync-over-ssh session.
#
# The user controls this command string, so guard against injection BEFORE eval:
# reject metacharacters that could run another command, substitute output, redirect,
# or chain commands. eval does perform word-splitting and glob expansion on the full
# CMD_STRING (including paths), but the guards below ensure only safe characters survive
# to that point. Brace expansion and tilde (~) on flags are rejected so a single request
# cannot fan out into a huge argument list or resolve outside the intended tree.
#
# Two-phase check:
#   Phase 1 — PREFIX_PART (flags before the ` . ` path separator): strict, rejects
#             everything that could be injection including parens and braces.
#   Phase 2 — full CMD_STRING: rejects chars rsync NEVER sends unescaped in paths;
#             parens and braces get special handling because rsync encodes them as
#             \( \) and \{ \} respectively, so bare versions indicate injection.
PREFIX_PART="${CMD_STRING% .*}"
prefix_forbidden='[$;&|<>(){}~`]'
full_forbidden='[$;&|<>~`]'
braces='[{}]'
# rsync always sends \( \) for a literal paren, so a bare paren is an injection.
bare_paren='(^|[^\\])[()]'
# eval reads a word that starts with "#" as a comment and drops the rest.
comment_word='(^|[[:space:]])#'
newline=$'\n'

if [[ "$PREFIX_PART" =~ $prefix_forbidden || "$CMD_STRING" == *"$newline"* ]]; then
  log_reject "Command contains forbidden shell metacharacters"
fi

# Dollar signs, command chaining, redirects, backticks, tildes and newlines never
# appear unescaped in rsync paths.
if [[ "$CMD_STRING" =~ $full_forbidden || "$CMD_STRING" =~ $bare_paren ]]; then
  log_reject "Command contains forbidden shell metacharacters"
fi

# rsync sends escaped braces, so a bare brace after the separator is an injection.
if [[ "$CMD_STRING" == *' . '* ]]; then
  AFTER_DOT="${CMD_STRING#*' . '}"
  if [[ "$AFTER_DOT" =~ $braces ]]; then
    log_reject "Command contains unescaped braces"
  fi
fi

if [[ "$CMD_STRING" =~ $comment_word ]]; then
  log_reject "Command contains an unescaped comment character"
fi

declare -a ARGS
eval "set -- $CMD_STRING" || log_reject "Could not parse command"
ARGS=("$@")

# Must have at least the command name
if [[ ${#ARGS[@]} -lt 1 ]]; then
  log_reject "Empty command"
fi

# First argument must be rsync
if [[ "${ARGS[0]}" != "rsync" ]]; then
  log_reject "Only rsync commands are allowed"
fi

# Without --server, rsync runs as a client and can start a remote shell. Without
# --sender, the client writes to this host.
if [[ "${ARGS[1]:-}" != "--server" || "${ARGS[2]:-}" != "--sender" ]]; then
  log_reject "Write operations not allowed (read-only mode)"
fi

# --sender alone does not make a pull read-only: --remove-source-files deletes on
# this host. The accepted options follow "rrsync -ro" of rsync 3.5.2. Options that
# delete files, write files, or name a second path are not in the lists.
SHORT_LETTERS='ACDEHIJNORSUWXbcdgklmnopqrtuvxyzKL'
# rsync takes the next word as the value of an option that needs one. So a value
# option is accepted only as --name=value. Each option word is then complete, and
# rsync and this script read the same words as options.
FLAG_OPTIONS=(
  append copy-unsafe-links delay-symlinks delay-updates dirs existing fake-super
  force from0 fsync fuzzy group hard-links ignore-errors ignore-existing
  ignore-missing-args ignore-times inplace links list-only mkpath msgs2stderr
  munge-links new-compress no-W no-implied-dirs no-msgs2stderr no-r no-relative
  no-specials numeric-ids old-compress one-file-system open-noatime owner partial
  perms preallocate recursive safe-links size-only specials stats super times
  use-qsort
)
VALUE_OPTIONS=(
  backup-dir block-size bwlimit checksum-choice checksum-seed compress-choice
  compress-level compress-threads groupmap iconv info log-format max-alloc
  max-size min-size modify-window skip-compress stderr suffix timeout usermap
)

# These options follow symlinks, which can lead out of the allowed paths.
if [[ "${#ALLOWED_PATHS[@]}" -gt 0 ]]; then
  SHORT_LETTERS="${SHORT_LETTERS//[KLk]/}"
  FLAG_OPTIONS=("${FLAG_OPTIONS[@]/#copy-unsafe-links/}")
fi

# A short option cluster can end with the capability text, such as -e.LsfxC.
cluster_re="^-[${SHORT_LETTERS}]*(e[0-9]*\.[A-Za-z0-9_]*)?\$"
number_re='^-[@B][0-9]+$'

is_allowed_option() {
  local option="$1" known
  local -a names
  if [[ "$option" == --*=* ]]; then
    names=("${VALUE_OPTIONS[@]}")
    option="${option%%=*}"
  elif [[ "$option" == --* ]]; then
    names=("${FLAG_OPTIONS[@]}")
  else
    [[ "$option" != "-" && ("$option" =~ $cluster_re || "$option" =~ $number_re) ]]
    return
  fi
  for known in "${names[@]}"; do
    [[ -n "$known" && "${option#--}" == "$known" ]] && return 0
  done
  return 1
}

# rsync server format: rsync --server --sender [opts] . <path>...
# Each word before the standalone "." is an option. Each word after it is a source
# path; a glob may have expanded to several.
declare -a RSYNC_PATHS=()
found_dot=false
skip_value=false
for arg in "${ARGS[@]:3}"; do
  if [[ "$skip_value" == "true" ]]; then
    # A pull does not use the backup directory on this host.
    skip_value=false
  elif [[ "$found_dot" == "true" ]]; then
    # rsync reads an option in any position.
    [[ "$arg" == -* ]] && log_reject "Option not allowed after the path separator: $arg"
    RSYNC_PATHS+=("$arg")
  elif [[ "$arg" == "." ]]; then
    found_dot=true
  elif [[ "$arg" == "--backup-dir" ]]; then
    skip_value=true
  elif ! is_allowed_option "$arg"; then
    log_reject "Option not allowed: $arg"
  fi
done

if [[ "$found_dot" != "true" || "${#RSYNC_PATHS[@]}" -eq 0 ]]; then
  log_reject "Could not parse rsync path"
fi

for rsync_path in "${RSYNC_PATHS[@]}"; do
  # Check for path traversal attempts
  if [[ "$rsync_path" == *".."* ]]; then
    log_reject "Path traversal not allowed"
  fi

  # If no allowed paths are configured, any path is permitted (Rsync mode).
  # If allowed paths are configured, enforce the path allowlist (RestrictedRsync mode).
  if [[ "${#ALLOWED_PATHS[@]}" -gt 0 ]]; then
    # Normalize path: resolve to absolute and remove trailing slashes
    if [[ -e "$rsync_path" ]]; then
      resolved_path=$(realpath "$rsync_path") || log_reject "Could not resolve path: $rsync_path"
    else
      resolved_path="${rsync_path%/}"
    fi

    path_allowed=false
    for allowed in "${ALLOWED_PATHS[@]}"; do
      allowed="${allowed%/}"
      if [[ "$resolved_path" == "$allowed" || "$resolved_path" == "$allowed"/* ]]; then
        path_allowed=true
        break
      fi
    done

    if [[ "$path_allowed" != "true" ]]; then
      log_reject "Path not in allowed list: $rsync_path"
    fi
  fi
done

# Log successful access
logger -t restricted-rsync -p auth.info "ALLOWED: user=${USER:-unknown} paths=${RSYNC_PATHS[*]}" ||
  echo "ALLOWED: user=${USER:-unknown} paths=${RSYNC_PATHS[*]}" >&2

# Execute rsync with the validated, expanded arguments.
exec "${ARGS[@]}"
