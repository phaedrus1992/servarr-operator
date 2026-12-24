#!/bin/bash
# Read-only rsync wrapper - enforces --sender and optionally restricts to allowed paths
set -eo pipefail

# Allowed paths (empty = allow any path)
ALLOWED_PATHS=(
  __ALLOWED_PATHS__
)

# Get the command string
# When used as a login shell, SSH invokes: /path/to/shell -c "command"
# When used with ForceCommand, SSH_ORIGINAL_COMMAND is set
if [[ "${1:-}" == "-c" && -n "${2:-}" ]]; then
  CMD_STRING="$2"
elif [[ -n "${SSH_ORIGINAL_COMMAND:-}" ]]; then
  CMD_STRING="$SSH_ORIGINAL_COMMAND"
else
  CMD_STRING=""
fi

log_reject() {
  logger -t restricted-rsync -p auth.warning "REJECTED: user=$USER reason=$1" ||
    echo "REJECTED: user=$USER reason=$1" >&2
  echo "Error: $1" >&2
  exit 1
}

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
case "$PREFIX_PART" in
*[\$\;\&\|\<\>\(\)\{\}~\`]* | *$'\n'*)
  log_reject "Command contains forbidden shell metacharacters"
  ;;
esac

# Check the full command for UNESCAPED dangerous characters. Rsync escapes special
# chars in paths (e.g. braces become \{ }, parens become \( \)), so they're safe.
# Bare unescaped chars indicate injection attempts.
case "$CMD_STRING" in
*[\$\;\&\|\<\>\~\`]* | *$'\n'*)
  # Dollar signs, command chaining, redirects, backticks, tildes, newlines
  # never appear unescaped in rsync paths.
  log_reject "Command contains forbidden shell metacharacters"
  ;;
*[\{\}]*)
  # Rsync sends escaped braces as \{ }, not bare { }
  # Bare braces indicate brace expansion injection; only check path portion
  if [[ "$CMD_STRING" == *' . '* ]]; then
    AFTER_DOT="${CMD_STRING#*' . '}"
    [[ "$AFTER_DOT" == *[\{\}]* ]] && log_reject "Command contains unescaped braces"
  fi
  ;;
esac
# Bare parens indicate injection — rsync always sends \( \) for literal parens.
# case-pattern *[(]* cannot distinguish \( from bare (; use ERE instead.
if [[ "$CMD_STRING" =~ (^|[^\\])[()] ]]; then
  log_reject "Command contains forbidden shell metacharacters"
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
LONG_OPTIONS=(
  append block-size bwlimit checksum-choice checksum-seed compress-choice
  compress-level compress-threads copy-unsafe-links delay-symlinks delay-updates
  dirs existing fake-super force from0 fsync fuzzy group groupmap hard-links
  iconv ignore-errors ignore-existing ignore-missing-args ignore-times info
  inplace links list-only log-format max-alloc max-size min-size mkpath
  modify-window msgs2stderr munge-links new-compress no-W no-implied-dirs
  no-msgs2stderr no-r no-relative no-specials numeric-ids old-compress
  one-file-system open-noatime owner partial perms preallocate recursive
  safe-links size-only skip-compress specials stats stderr suffix super timeout
  times use-qsort usermap
)

# These options follow symlinks, which can lead out of the allowed paths.
if [[ "${#ALLOWED_PATHS[@]}" -gt 0 ]]; then
  SHORT_LETTERS="${SHORT_LETTERS//[KLk]/}"
  LONG_OPTIONS=("${LONG_OPTIONS[@]/#copy-unsafe-links/}")
fi

# A short option cluster can end with the capability text, such as -e.LsfxC.
cluster_re="^-[${SHORT_LETTERS}]*(e[0-9]*\.[A-Za-z0-9_]*)?\$"
number_re='^-[@B][0-9]+$'

is_allowed_option() {
  local option="$1" name known
  if [[ "$option" == --* ]]; then
    name="${option#--}"
    name="${name%%=*}"
    for known in "${LONG_OPTIONS[@]}"; do
      [[ -n "$known" && "$name" == "$known" ]] && return 0
    done
    return 1
  fi
  [[ "$option" != "-" && ("$option" =~ $cluster_re || "$option" =~ $number_re) ]]
}

# rsync server format: rsync --server --sender [opts] . <path>...
# Each word before the standalone "." is an option. Each word after it is a source
# path; a glob may have expanded to several.
declare -a RSYNC_PATHS=()
found_dot=false
for arg in "${ARGS[@]:3}"; do
  if [[ "$found_dot" == "true" ]]; then
    # rsync reads an option in any position.
    [[ "$arg" == -* ]] && log_reject "Option not allowed after the path separator: $arg"
    RSYNC_PATHS+=("$arg")
  elif [[ "$arg" == "." ]]; then
    found_dot=true
  elif ! is_allowed_option "$arg"; then
    log_reject "Option not allowed (read-only mode): $arg"
  fi
done

if [[ "${#RSYNC_PATHS[@]}" -eq 0 ]]; then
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
logger -t restricted-rsync -p auth.info "ALLOWED: user=$USER paths=${RSYNC_PATHS[*]}" ||
  echo "ALLOWED: user=$USER paths=${RSYNC_PATHS[*]}" >&2

# Execute rsync with the validated, expanded arguments.
exec "${ARGS[@]}"
