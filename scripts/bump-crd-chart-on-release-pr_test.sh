#!/usr/bin/env bash
# Tests for bump-crd-chart-on-release-pr.sh, with a scratch origin repository.
set -euo pipefail

scripts="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -r -f -- "$work"' EXIT
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid

git init -q --bare -b main "$work/origin.git"
git clone -q "$work/origin.git" "$work/repo" 2>/dev/null
cd "$work/repo"
mkdir -p charts/servarr-crds/templates scripts
cp "$scripts/bump-crd-chart-version.sh" scripts/
cat >"$work/gh" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' '[{"number":7,"headRefOid":"abc","isCrossRepository":false}]'
EOF
chmod +x "$work/gh"
export PATH="$work:$PATH"
unset GH_TOKEN
printf 'version: 1.0.0\nappVersion: "1.0.0"\n' >charts/servarr-crds/Chart.yaml
echo "kind: A" >charts/servarr-crds/templates/a.yaml
printf '{".": "1.0.0"}\n' >.release-please-manifest.json
git add -A
git commit -q -m "chore: start"
git tag v1.0.0
git push -q origin main v1.0.0
git switch -q -c release-please--branches--main
printf '{".": "1.1.0"}\n' >.release-please-manifest.json
git commit -q -am "chore(main): release 1.1.0"
git push -q origin HEAD
git switch -q main
# A later commit on the base that the release branch does not hold.
echo "  field: 1" >>charts/servarr-crds/templates/a.yaml
git commit -q -am "docs: a description"
git push -q origin main

bash "$scripts/bump-crd-chart-on-release-pr.sh" main >/dev/null
got="$(git show origin/release-please--branches--main:charts/servarr-crds/Chart.yaml | head -1)"
if [[ "$got" != "version: 1.1.0" ]]; then
  echo "FAIL: the release branch has '$got', want 'version: 1.1.0'" >&2
  exit 1
fi
before="$(git ls-remote origin refs/heads/release-please--branches--main)"
git switch -q main
bash "$scripts/bump-crd-chart-on-release-pr.sh" main >/dev/null
if [[ "$(git ls-remote origin refs/heads/release-please--branches--main)" != "$before" ]]; then
  echo "FAIL: a second run changed the release branch" >&2
  exit 1
fi
[[ "$(git rev-parse --abbrev-ref HEAD)" == main ]] || {
  echo "FAIL: the script left the checkout on another branch" >&2
  exit 1
}
printf '#!/usr/bin/env bash\necho "[]"\n' >"$work/gh"
bash "$scripts/bump-crd-chart-on-release-pr.sh" main >/dev/null || {
  echo "FAIL: no open release PR must pass" >&2
  exit 1
}
echo "all bump-crd-chart-on-release-pr tests passed"
