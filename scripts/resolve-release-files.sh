#!/usr/bin/env bash
# Keeps the release version of the target branch during a forward-merge.
#
# Usage: resolve-release-files.sh
#
# Run it in the repository root, during a merge that is not committed. The target
# branch is HEAD. A patch release changes the version values, the changelog, and
# the release manifest, and the target keeps its own copy of each. Other lines of
# Cargo.toml, Cargo.lock, and Chart.yaml merge as usual.
#
# Exit 0: no conflict stays. Exit 1: it names the files with a conflict.
set -euo pipefail

tmp="$(mktemp -d)"
trap 'rm -r -f -- "$tmp"' EXIT

base="$(git merge-base HEAD MERGE_HEAD)"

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
      else if (name in line && name in local) { $0 = line[name] }
    }
    # A local package has no source line.
    kind == "Cargo.lock" && pass == 1 && /^name = / { local[name] = 1 }
    kind == "Cargo.lock" && pass == 1 && /^source = / { delete local[name] }
    kind == "Chart.yaml" && /^(version|appVersion): / {
      if (pass == 1) { wanted[$1] = $0 }
      else if ($1 in wanted) { $0 = wanted[$1] }
    }
    pass == 2 { print }
  ' "$2" "$3"
}

for file in CHANGELOG.md .release-please-manifest.json; do
  if git cat-file -e "HEAD:$file" 2>/dev/null; then
    git checkout -q HEAD -- "$file"
  fi
done

version_files="$(git ls-files -- Cargo.toml Cargo.lock 'charts/*/Chart.yaml' | sort -u)"
for file in $version_files; do
  # A file that one side added or removed keeps the result of git.
  git show "HEAD:$file" >"$tmp/target" 2>/dev/null || continue
  git show "$base:$file" >"$tmp/base.raw" 2>/dev/null || continue
  git show "MERGE_HEAD:$file" >"$tmp/source.raw" 2>/dev/null || continue
  with_target_versions "$file" "$tmp/target" "$tmp/base.raw" >"$tmp/base"
  with_target_versions "$file" "$tmp/target" "$tmp/source.raw" >"$tmp/source"
  if git merge-file -q -p "$tmp/target" "$tmp/base" "$tmp/source" >"$tmp/merged"; then
    cat "$tmp/merged" >"$file"
    git add -- "$file"
  fi
done

left="$(git diff --name-only --diff-filter=U)"
if [[ -n "$left" ]]; then
  echo "these files have a conflict:" >&2
  echo "$left" >&2
  exit 1
fi
echo "no conflict stays"
