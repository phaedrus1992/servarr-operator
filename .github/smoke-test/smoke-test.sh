#!/usr/bin/env bash
set -euo pipefail

# Kill the current port-forwarder when the script exits, so an interrupted run
# does not leave it running.
PF_PID=""
stop_pf() {
  [[ -n "$PF_PID" ]] || return 0
  kill "$PF_PID" 2>/dev/null || true
  wait "$PF_PID" 2>/dev/null || true
  PF_PID=""
}
trap stop_pf EXIT

# App name -> default port mapping (from image-defaults.toml)
declare -A APP_PORTS=(
  [bazarr]=6767
  [cleanuparr]=11011
  [houndarr]=8877
  [jackett]=9117
  [jellyfin]=8096
  [lidarr]=8686
  [maintainerr]=6246
  [plex]=32400
  [prowlarr]=9696
  [radarr]=7878
  [sabnzbd]=8080
  [seerr]=5055
  [sonarr]=8989
  [subgen]=9000
  [tautulli]=8181
  [transmission]=9091
  [unpackerr]=5656
)

APPS=("${!APP_PORTS[@]}")
MIN_READY=${#APPS[@]}

echo "Phase 1: Waiting for deployments to become ready (${MIN_READY} apps)"

# kubectl wait blocks on the API server's own watch stream for the Available
# condition — it wakes up on the actual state-change event, not a fixed poll
# interval. --timeout is a single overall ceiling, not a per-poll magic number.
DEPLOYMENT_ARGS=("${APPS[@]/#/deployment/}")
if kubectl wait --for=condition=Available --timeout=10m "${DEPLOYMENT_ARGS[@]}"; then
  echo "All ${#APPS[@]} deployments are ready."
else
  echo "ERROR: not every deployment reached Available"
  echo "Deployment status:"
  kubectl get deployments -o wide
  for app in "${APPS[@]}"; do
    ready=$(kubectl get deployment "$app" -o jsonpath='{.status.readyReplicas}' 2>/dev/null || echo "0")
    if [[ "${ready:-0}" -lt 1 ]]; then
      echo ""
      echo "--- ${app}: pod events ---"
      kubectl describe pod -l "app.kubernetes.io/name=${app}" 2>&1 | tail -20
      echo "--- ${app}: container logs ---"
      kubectl logs -l "app.kubernetes.io/name=${app}" --tail=30 --all-containers 2>&1
    fi
  done
  exit 1
fi

# The account of Cleanuparr needs the live image, which no mock stands in for (#974).
if ! kubectl wait --for=jsonpath='{.status.conditions[?(@.conditionType=="BootstrapReady")].status}'=True \
  --timeout=5m servarrapp/cleanuparr; then
  echo "ERROR: the Cleanuparr bootstrap did not finish"
  kubectl get servarrapp cleanuparr -o jsonpath='{.status.conditions}'
  exit 1
fi

echo ""
echo "Phase 2: HTTP health checks via port-forward"

pass=0
fail=0
for app in "${APPS[@]}"; do
  port=${APP_PORTS[$app]}
  local_port=$((port + 10000))

  # Phase 1 waited for every deployment to be Available, so an app that is unreadable or not
  # ready here is a failure, not a skip.
  if ! ready=$(kubectl get deployment "$app" -o jsonpath='{.status.readyReplicas}'); then
    echo "  ${app}: FAIL (cannot read the deployment status)"
    fail=$((fail + 1))
    continue
  fi
  if [[ "${ready:-0}" -lt 1 ]]; then
    echo "  ${app}: FAIL (not ready after Phase 1)"
    fail=$((fail + 1))
    continue
  fi

  echo -n "  ${app} (port ${port} -> localhost:${local_port}): "

  # Start port-forward in background
  kubectl port-forward "deployment/${app}" "${local_port}:${port}" &
  PF_PID=$!

  # Wait for port-forward to be ready
  sleep 3

  # Curl the app — accept any HTTP response (200, 302, 401, etc.)
  status=$(curl -s -o /dev/null -w "%{http_code}" --max-time 10 "http://localhost:${local_port}/" 2>/dev/null || echo "000")

  # Kill port-forward
  stop_pf

  if [[ "$status" == "000" ]]; then
    echo "FAIL (no response)"
    fail=$((fail + 1))
  else
    echo "OK (HTTP ${status})"
    pass=$((pass + 1))
  fi
done

echo ""
echo "Results: ${pass} passed, ${fail} failed"

if [[ $fail -ne 0 ]]; then
  echo "ERROR: ${fail} health check(s) failed"
  exit 1
fi

if [[ $pass -lt $MIN_READY ]]; then
  echo "ERROR: Only ${pass} apps passed health checks (need ${MIN_READY})"
  exit 1
fi

echo "Smoke tests passed."

# ---------------------------------------------------------------------------
# Phase 3: adminCredentials transition
#
# The MediaStack 'media' was deployed WITHOUT adminCredentials.  Patch it now
# to add them, which exercises the reconcile path that applies credentials to
# already-running apps.  This transition is the most likely source of bugs
# (the first-time credential injection code path).
# ---------------------------------------------------------------------------

echo ""
echo "Phase 3: adminCredentials transition — patching MediaStack to add credentials"

# Capture current deployment generation for each media app before patching.
# We wait for the generation to increase (operator reconciled + patched the
# Deployment) and then for the rollout to complete (new pods ready).
#
# Only apps whose Deployments change when adminCredentials is added are checked:
#   - media-sonarr:      checksum annotation triggers a rolling update
#   - media-transmission: FILE__USER/FILE__PASS env vars trigger a rolling update
# media-jellyfin is excluded: auth is configured via live API only, so the
# Deployment spec never changes and no rolling update is triggered.
declare -A PRE_GEN
for app in media-sonarr media-transmission; do
  if ! gen=$(kubectl get deployment "$app" -o jsonpath='{.metadata.generation}'); then
    echo "ERROR: cannot read the generation of ${app} before the patch" >&2
    exit 1
  fi
  PRE_GEN[$app]=$gen
done

kubectl patch mediastack media --type=merge \
  -p '{"spec":{"defaults":{"adminCredentials":{"secretName":"smoke-admin"}}}}'

echo "  Patch applied. Waiting for the operator to reconcile media-sonarr and media-transmission..."
# Wait for each Deployment's generation to actually reach PRE_GEN+1 first —
# kubectl rollout status alone can return trivially true against a Deployment
# the operator hasn't reconciled yet, since nothing has changed there so far.
# kubectl wait's jsonpath condition only supports equality, not !=, but a
# generation always increments by exactly 1 per spec change, so waiting for
# that exact next value is equivalent to "wait for it to change" here.
for app in media-sonarr media-transmission; do
  next_gen=$((PRE_GEN[$app] + 1))
  if ! kubectl wait --for="jsonpath={.metadata.generation}=${next_gen}" \
    --timeout=5m "deployment/${app}"; then
    echo "ERROR: operator never bumped ${app}'s Deployment generation after the credential patch"
    kubectl get deployments -l "app.kubernetes.io/instance=media" -o wide
    exit 1
  fi
done

echo "  Reconciled. Waiting for the rollouts to complete..."
if kubectl rollout status --timeout=5m deployment/media-sonarr deployment/media-transmission; then
  echo "  All media-* deployments completed their rollout."
else
  echo "ERROR: media-* rollouts did not complete after the credential transition"
  kubectl get deployments -l "app.kubernetes.io/instance=media" -o wide
  exit 1
fi

# ---------------------------------------------------------------------------
# Phase 4: Admin credential verification
#
# The MediaStack now has adminCredentials pointing at the 'smoke-admin' Secret.
# The operator calls PUT /api/v3/config/host for Sonarr and calls the API for
# Jellyfin/Transmission.  We verify each mechanism works.
# ---------------------------------------------------------------------------

echo ""
echo "Phase 4: Admin credential verification (MediaStack 'media')"

ADMIN_USER=$(kubectl get secret smoke-admin -o jsonpath='{.data.username}' | base64 -d)
ADMIN_PASS=$(kubectl get secret smoke-admin -o jsonpath='{.data.password}' | base64 -d)

# All media-* deployments are already confirmed ready by Phase 3.
# Extra dwell time for the operator to finish live API credential-sync calls
# (Jellyfin startup wizard can take a moment to respond after first boot).
sleep 40

# Helper: port-forward to a deployment, run a check function, then clean up.
# Usage: with_port_forward <deployment> <remote_port> <local_port> <check_fn>
with_port_forward() {
  local deploy=$1 rport=$2 lport=$3 check_fn=$4
  # Forward to the newest running pod, not to the Deployment. A RollingUpdate keeps a
  # terminating replica around for a while, and port-forwarding the Deployment can pick it:
  # phase 3 patches credentials and rolls the pod, so the old replica still answers with the
  # pre-patch configuration (#879).
  local pod
  pod=$(kubectl get pods -l "app.kubernetes.io/instance=${deploy}" -o json 2>/dev/null |
    python3 -c '
import json
import sys

pods = [
    p for p in json.load(sys.stdin).get("items", [])
    if not p["metadata"].get("deletionTimestamp")
    and p.get("status", {}).get("phase") == "Running"
]
pods.sort(key=lambda p: p["metadata"]["creationTimestamp"], reverse=True)
print(pods[0]["metadata"]["name"] if pods else "")
')
  if [[ -z "$pod" ]]; then
    echo "  ${deploy}: FAIL (no running pod found)"
    return 1
  fi
  echo "  ${deploy}: port-forward to pod/${pod}"
  PF_POD="$pod"
  kubectl port-forward "pod/${pod}" "${lport}:${rport}" &>/dev/null &
  PF_PID=$!
  sleep 3
  local result=0
  "$check_fn" "$lport" || result=$?
  stop_pf
  return "$result"
}

cred_pass=0
cred_fail=0

# --- Sonarr: operator applies Forms auth credentials via PUT /api/v3/config/host.
#
# Verification sequence:
#   1. Unauthenticated API call returns 401 (Forms auth enforced).
#   2. GET /login returns 200 — the login page is shown, not the first-run
#      setup wizard (which would mean credentials were never applied).
#   3. POST /login with correct credentials redirects to the dashboard (not
#      back to /login?loginFailed=...).
#
# Retry up to 60s because Sonarr may still be initialising on first boot. ---
check_sonarr_auth() {
  local lport=$1

  local deadline=$(($(date +%s) + 60))
  while true; do
    # Step 1: unauthenticated API must return 401.
    local status_api
    status_api=$(curl -s -o /dev/null -w "%{http_code}" --max-time 10 \
      "http://localhost:${lport}/api/v3/system/status" 2>/dev/null || echo "000")

    if [[ "$status_api" != "401" ]]; then
      if [[ $(date +%s) -ge $deadline ]]; then
        echo "  media-sonarr: FAIL (expected unauthenticated API to return 401, got ${status_api})"
        return 1
      fi
      sleep 10
      continue
    fi

    # Step 2: /login must return 200 (not a redirect to the setup wizard).
    local login_status
    login_status=$(curl -s -o /dev/null -w "%{http_code}" --max-time 10 \
      -L "http://localhost:${lport}/login" 2>/dev/null || echo "000")

    if [[ "$login_status" != "200" ]]; then
      if [[ $(date +%s) -ge $deadline ]]; then
        echo "  media-sonarr: FAIL (expected /login to return 200, got ${login_status}" \
          "— first-run setup wizard may still be active)"
        return 1
      fi
      sleep 10
      continue
    fi

    # Step 3: POST /login with correct credentials must redirect to the
    # dashboard.  A redirect back to /login (with loginFailed) means the
    # credentials were not applied.
    local location
    location=$(curl -si --max-time 10 \
      -X POST "http://localhost:${lport}/login?returnUrl=%2F" \
      -H 'Content-Type: application/x-www-form-urlencoded' \
      --data-urlencode "username=${ADMIN_USER}" \
      --data-urlencode "password=${ADMIN_PASS}" \
      2>/dev/null | grep -i "^location:" | awk '{print $2}' | tr -d '\r')

    if [[ -z "$location" ]]; then
      if [[ $(date +%s) -ge $deadline ]]; then
        echo "  media-sonarr: FAIL (POST /login returned no Location header)"
        return 1
      fi
      sleep 10
      continue
    fi

    if [[ "$location" == *"/login"* ]]; then
      if [[ $(date +%s) -ge $deadline ]]; then
        echo "  media-sonarr: FAIL (POST /login redirected to ${location} — credentials rejected)"
        return 1
      fi
      sleep 10
      continue
    fi

    echo "  media-sonarr: OK (Forms auth: unauth API=401, login page reachable, credentials authenticate)"
    return 0
  done
}

echo -n ""
if with_port_forward media-sonarr 8989 28989 check_sonarr_auth; then
  cred_pass=$((cred_pass + 1))
else
  cred_fail=$((cred_fail + 1))
fi

# --- Transmission: session-set enables RPC auth.
#
# Transmission answers a request with no X-Transmission-Session-Id with 409 and
# that header, before it checks credentials. Get the session ID with the admin
# credentials, then prove auth with it:
#   1. Request with credentials, no session ID → 409 + X-Transmission-Session-Id
#   2. Request with session ID, no credentials → 401
#   3. Request with session ID + credentials   → 200
#
# Retry up to 60s because auth is applied by a custom-cont-init.d script that
# runs during container startup. ---
session_id_from() {
  awk 'tolower($0) ~ /x-transmission-session-id:/ { sub(/\r$/, "", $2); print $2; exit }'
}

dump_transmission_pod() {
  [[ -n "${PF_POD:-}" ]] || return 0
  echo "  media-transmission: pod/${PF_POD} settings:"
  kubectl exec "pod/${PF_POD}" -c transmission -- \
    sh -c 'ls -ln /config/settings.json; cat /config/settings.json' 2>&1 |
    sed 's/^/    /'
  echo "  media-transmission: pod/${PF_POD} config dir and uids:"
  kubectl exec "pod/${PF_POD}" -c transmission -- \
    sh -c 'stat -c "%n %u:%g %a %y" /config /config/settings.json; ls -ldn /config; ls -ln /config/settings.json; id abc; ps -eo uid,args | grep transmission-da; mount | grep -E "on /config|on /downloads"; s6-setuidgid abc sh -c "echo x >> /config/settings.json" 2>&1; echo "write-as-abc=$?"' 2>&1 |
    sed 's/^/    /'
  echo "  media-transmission: pod/${PF_POD} lsm and inode flags:"
  kubectl exec "pod/${PF_POD}" -c transmission -- \
    sh -c 'ls -Z /config/settings.json 2>&1; lsattr /config/settings.json 2>&1; echo "daemon: $(cat /proc/$(pgrep -x transmission-da)/attr/current 2>&1)"; echo "exec:   $(cat /proc/self/attr/current 2>&1)"' 2>&1 |
    sed 's/^/    /'
  echo "  media-transmission: pod/${PF_POD} node audit:"
  node=$(kubectl get nodes -o jsonpath='{.items[0].metadata.name}')
  docker exec "$node" dmesg 2>/dev/null | grep -iE "apparmor|avc|denied" | tail -20 | sed 's/^/    /'
  echo "  media-transmission: pod/${PF_POD} security context:"
  kubectl get pod "${PF_POD}" -o jsonpath='{.spec.securityContext}{"\n"}{.spec.containers[0].securityContext}{"\n"}' 2>&1 |
    sed 's/^/    /'
  echo "  media-transmission: pod/${PF_POD} startup logs:"
  kubectl logs "pod/${PF_POD}" -c transmission --timestamps --tail=80 2>&1 | sed 's/^/    /'
  echo "  media-transmission: pod/${PF_POD} apply-settings logs:"
  kubectl logs "pod/${PF_POD}" -c apply-settings --timestamps --tail=40 2>&1 | sed 's/^/    /'
}

check_transmission_auth() {
  local lport=$1

  echo "  media-transmission: $(date -u +%FT%TZ) pre-check stat:"
  kubectl exec "pod/${PF_POD}" -c transmission -- \
    stat -c '%n %u:%g %a %y' /config /config/settings.json 2>&1 | sed 's/^/    /'

  local deadline=$(($(date +%s) + 60))
  while true; do
    # Step 1: get the session ID with the admin credentials.
    local challenge session_id curl_rc=0
    challenge=$(curl -sSi --max-time 10 \
      -X POST "http://localhost:${lport}/transmission/rpc" \
      -H 'Content-Type: application/json' \
      -u "${ADMIN_USER}:${ADMIN_PASS}" \
      -d '{"method":"session-get"}' 2>&1) || curl_rc=$?
    session_id=$(printf '%s\n' "$challenge" | session_id_from)

    if [[ -z "$session_id" ]]; then
      if [[ $(date +%s) -ge $deadline ]]; then
        if [[ $curl_rc -ne 0 ]]; then
          # A transport fault says nothing about the credentials.
          echo "  media-transmission: FAIL (no RPC connection, curl exit ${curl_rc}: ${challenge})"
        else
          echo "  media-transmission: FAIL (the RPC answer has no session ID)"
        fi
        dump_transmission_pod
        return 1
      fi
      sleep 10
      continue
    fi

    # Step 2: with session ID but no credentials → 401
    local status_no_auth no_auth_rc=0
    status_no_auth=$(curl -s -o /dev/null -w "%{http_code}" --max-time 10 \
      -X POST "http://localhost:${lport}/transmission/rpc" \
      -H 'Content-Type: application/json' \
      -H "X-Transmission-Session-Id: ${session_id}" \
      -d '{"method":"session-get"}' 2>/dev/null) || no_auth_rc=$?

    # Step 3: with session ID + correct credentials → 200
    local status_with_auth with_auth_rc=0
    status_with_auth=$(curl -s -o /dev/null -w "%{http_code}" --max-time 10 \
      -X POST "http://localhost:${lport}/transmission/rpc" \
      -H 'Content-Type: application/json' \
      -H "X-Transmission-Session-Id: ${session_id}" \
      -u "${ADMIN_USER}:${ADMIN_PASS}" \
      -d '{"method":"session-get"}' 2>/dev/null) || with_auth_rc=$?

    if [[ "$status_no_auth" == "401" && "$status_with_auth" == "200" ]]; then
      echo "  media-transmission: OK (auth enforced: no-creds=401, correct-creds=200)"
      return 0
    fi

    if [[ $(date +%s) -ge $deadline ]]; then
      echo "  media-transmission: FAIL (expected no-creds=401 and correct-creds=200," \
        "got no-creds=${status_no_auth} and correct-creds=${status_with_auth};" \
        "curl exits ${no_auth_rc} and ${with_auth_rc})"
      dump_transmission_pod
      return 1
    fi
    sleep 10
  done
}

if with_port_forward media-transmission 9091 29091 check_transmission_auth; then
  cred_pass=$((cred_pass + 1))
else
  cred_fail=$((cred_fail + 1))
fi

# --- Jellyfin: startup wizard set the admin account → credentials authenticate ---
# Retry up to 60s because the startup wizard may still be processing on first boot.
check_jellyfin_auth() {
  local lport=$1
  local auth_header
  auth_header='MediaBrowser Client="servarr-operator", Device="servarr-operator",'
  auth_header+=' DeviceId="servarr-operator-device", Version="1.0.0"'

  local deadline=$(($(date +%s) + 60))
  while true; do
    local status
    status=$(curl -s -o /dev/null -w "%{http_code}" --max-time 10 \
      -X POST "http://localhost:${lport}/Users/AuthenticateByName" \
      -H "X-Emby-Authorization: ${auth_header}" \
      -H 'Content-Type: application/json' \
      -d "{\"Username\":\"${ADMIN_USER}\",\"Pw\":\"${ADMIN_PASS}\"}" \
      2>/dev/null || echo "000")

    if [[ "$status" == "200" ]]; then
      echo "  media-jellyfin: OK (admin credentials authenticate successfully)"
      return 0
    fi

    if [[ $(date +%s) -ge $deadline ]]; then
      echo "  media-jellyfin: FAIL (expected 200 from AuthenticateByName, got ${status})"
      return 1
    fi
    sleep 10
  done
}

if with_port_forward media-jellyfin 8096 28096 check_jellyfin_auth; then
  cred_pass=$((cred_pass + 1))
else
  cred_fail=$((cred_fail + 1))
fi

echo ""
echo "Credential check results: ${cred_pass} passed, ${cred_fail} failed"

if [[ $cred_fail -ne 0 ]]; then
  echo "ERROR: ${cred_fail} credential check(s) failed"
  exit 1
fi

echo "All smoke tests passed."
