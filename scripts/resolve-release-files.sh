#!/usr/bin/env bash
# Prints the tree of a forward-merge that keeps the release version of the target.
#
# Usage: resolve-release-files.sh <target-commit> <source-commit>
#
# A patch release changes the version values, the changelog, and the release
# manifest, and the target keeps its own copy of each. Other lines of Cargo.toml,
# Cargo.lock, and Chart.yaml merge as usual. It reads and writes git objects only,
# so the job that pushes a merge can compute the tree without checking it out.
#
# Exit 0: it prints the tree. Exit 1: it names the files with a conflict.
# Exit 3: it cannot compute the merge. Exit 2: bad usage.
set -Eeuo pipefail
trap 'exit 3' ERR

if (($# != 2)); then
  echo "usage: resolve-release-files.sh <target-commit> <source-commit>" >&2
  exit 2
fi
target="$1"
source_commit="$2"

tmp="$(mktemp -d)"
trap 'rm -r -f -- "$tmp"' EXIT

base="$(git merge-base "$target" "$source_commit")"

merge_status=0
git merge-tree --write-tree --name-only --no-messages -z "$target" "$source_commit" \
  >"$tmp/merge" || merge_status=$?
if ((merge_status > 1)); then
  echo "git cannot merge $source_commit into $target" >&2
  exit 3
fi
tree=""
conflicts=()
while IFS= read -r -d '' entry; do
  if [[ -z "$tree" ]]; then
    tree="$entry"
  elif [[ -n "$entry" ]]; then
    conflicts+=("$entry")
  fi
done <"$tmp/merge"

export GIT_INDEX_FILE="$tmp/index"
git read-tree "$tree"

# Prints "<mode> <blob>" of a file in a commit, or nothing when it is absent.
entry_of() {
  local listing
  listing="$(git ls-tree "$1" -- "$2")"
  awk '{ print $1, $3 }' <<<"$listing"
}

# Prints <other> with the version values of <target>.
# with_target_versions <file> <target> <other>
with_target_versions() {
  local file="$1"
  awk -v kind="${file##*/}" '
    FNR == 1 { pass++; section = ""; name = "" }
    /^\[/ { section = $0; name = "" }
    kind == "Cargo.lock" && /^name = / { name = $3 }
    kind == "Cargo.toml" && section == "[workspace.package]" && /^version = / {
      if (pass == 1) { wanted["workspace"] = $0 }
      else if ("workspace" in wanted) { $0 = wanted["workspace"] }
    }
    kind == "Cargo.lock" && /^version = / && name != "" {
      if (pass == 1) { line[name] = $0 }
      else if (name in line && name in own) { $0 = line[name] }
    }
    # A local package has no source line.
    kind == "Cargo.lock" && pass == 1 && /^name = / { own[name] = 1 }
    kind == "Cargo.lock" && pass == 1 && /^source = / { delete own[name] }
    kind == "Chart.yaml" && /^(version|appVersion): / {
      if (pass == 1) { wanted[$1] = $0 }
      else if ($1 in wanted) { $0 = wanted[$1] }
    }
    pass == 2 { print }
  ' "$2" "$3"
}

resolved=()
for file in CHANGELOG.md .release-please-manifest.json; do
  ours="$(entry_of "$target" "$file")"
  [[ -n "$ours" ]] || continue
  read -r mode blob <<<"$ours"
  git update-index --add --cacheinfo "$mode,$blob,$file"
  resolved+=("$file")
done

git ls-tree -r -z --name-only "$target" -- Cargo.toml Cargo.lock charts >"$tmp/files"
failed=()
while IFS= read -r -d '' file; do
  [[ "$file" == Cargo.* || "$file" == */Chart.yaml ]] || continue
  ours="$(entry_of "$target" "$file")"
  older="$(entry_of "$base" "$file")"
  theirs="$(entry_of "$source_commit" "$file")"
  # A file that one side added or removed keeps the result of git.
  [[ -n "$older" && -n "$theirs" ]] || continue
  git cat-file blob "${ours#* }" >"$tmp/target"
  git cat-file blob "${older#* }" >"$tmp/base.raw"
  git cat-file blob "${theirs#* }" >"$tmp/source.raw"
  with_target_versions "$file" "$tmp/target" "$tmp/base.raw" >"$tmp/base"
  with_target_versions "$file" "$tmp/target" "$tmp/source.raw" >"$tmp/source"
  # A conflict here counts even when git merged the raw files cleanly.
  if git merge-file -q -p "$tmp/target" "$tmp/base" "$tmp/source" >"$tmp/merged"; then
    blob="$(git hash-object -w --stdin <"$tmp/merged")"
    git update-index --add --cacheinfo "${ours%% *},$blob,$file"
    resolved+=("$file")
  else
    failed+=("$file")
  fi
done <"$tmp/files"

left=("${failed[@]+"${failed[@]}"}")
for file in "${conflicts[@]+"${conflicts[@]}"}"; do
  case " ${resolved[*]-} ${failed[*]-} " in
  *" $file "*) ;;
  *) left+=("$file") ;;
  esac
done
if [[ -n "${left[*]-}" ]]; then
  echo "these files have a conflict:" >&2
  printf '%s\n' "${left[@]}" >&2
  exit 1
fi
git write-tree
