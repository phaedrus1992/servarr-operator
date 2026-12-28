#!/usr/bin/env bash
# Access test of the file server image. It builds the image, starts it with
# read-only volumes, and checks what a sync user can and cannot do.
# Usage: images/file-server/test.sh   (needs a running Docker engine)
set -Eeuo pipefail
trap 'echo "FAIL line $LINENO: $BASH_COMMAND" >&2' ERR

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
id="fs-test-$$"
image="$id-image"
server="$id-server"
failures=0

cleanup() {
  docker rm -f "$server" "$id-client" >/dev/null 2>&1 || true
  docker volume rm "$id-alice" "$id-bob" "$id-keys" "$id-conf" "$id-client-keys" >/dev/null 2>&1 || true
  docker network rm "$id" >/dev/null 2>&1 || true
  docker image rm "$image" >/dev/null 2>&1 || true
}
trap cleanup EXIT

docker build -q -t "$image" "$here" >/dev/null
docker network create "$id" >/dev/null

# Run a root shell in a throwaway container of the image.
tool() {
  docker run --rm -i --network "$id" --entrypoint sh "$@"
}

# shellcheck disable=SC2016 # the container shell expands the variables
tool -v "$id-client-keys:/ck" -v "$id-keys:/ak" "$image" -c '
  set -e
  ssh-keygen -q -t ed25519 -N "" -f /ck/id
  for u in alice bob carol; do cp /ck/id.pub /ak/$u; done
  chmod 755 /ak && chmod 644 /ak/*'

# The data belongs to the sync user, so file ownership does not refuse a write. The
# read-only mount and the sshd settings do.
tool -v "$id-alice:/a" -v "$id-bob:/b" "$image" -c '
  set -e
  echo alice-film >/a/film.mkv
  echo bob-secret >/b/secret
  ln -s /srv/users/bob/movies/secret /a/to-bob
  ln -s ../../../../etc/passwd /a/to-passwd
  chown -R 1000:1000 /a
  chown -R 1001:1001 /b'

tool -v "$id-conf:/c" -v "$here/testdata:/t:ro" "$image" -c 'cp /t/10-servarr-files.conf /c/'

# Each key file is its own read-only mount, as in the pod.
docker run -d --name "$server" --network "$id" --cap-drop ALL \
  --ulimit nofile=1048576:1048576 \
  --cap-add CHOWN --cap-add SETGID --cap-add SETUID \
  --cap-add NET_BIND_SERVICE --cap-add SYS_CHROOT \
  -e "SSH_USERS=alice:1000:1000:/bin/sh,bob:1001:1000:/bin/sh,carol:1002:100:/bin/sh" \
  --mount "type=volume,src=$id-keys,dst=/etc/authorized_keys/alice,volume-subpath=alice,readonly" \
  --mount "type=volume,src=$id-keys,dst=/etc/authorized_keys/bob,volume-subpath=bob,readonly" \
  --mount "type=volume,src=$id-keys,dst=/etc/authorized_keys/carol,volume-subpath=carol,readonly" \
  -v "$id-conf:/etc/ssh/sshd_config.d:ro" \
  -v "$id-alice:/srv/users/alice/movies:ro" \
  -v "$id-bob:/srv/users/bob/movies:ro" \
  "$image" /usr/sbin/sshd -D -e -f /etc/ssh/sshd_config -p 2222 -p 2223 >/dev/null

# One client container keeps the key and its output folder between checks.
docker run -d --name "$id-client" --network "$id" -v "$id-client-keys:/ck:ro" \
  --entrypoint sleep "$image" 600 >/dev/null

client() {
  docker exec -i "$id-client" sh -c "$1"
}

opts="-i /ck/id -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o BatchMode=yes -o LogLevel=ERROR -o ConnectTimeout=5"
rsh="ssh $opts -p 2222"

if ! client "for i in \$(seq 1 30); do nc -z $server 2223 && exit 0; sleep 1; done; exit 1"; then
  docker logs "$server" >&2
  echo "FAIL the server did not listen on port 2223" >&2
  exit 1
fi

pass() { echo "ok   $1"; }
fail() {
  echo "FAIL $1"
  failures=$((failures + 1))
}
# A high limit of the node must not reach sshd (#1155).
limit="$(docker exec "$server" sh -c "awk '/^Max open files/ {print \$4}' /proc/1/limits")"
if [[ "$limit" == 65536 ]]; then
  pass "sshd runs with a low open-file limit"
else
  fail "the open-file limit of sshd is $limit"
fi
allows() { if client "$2" >/dev/null 2>&1; then pass "$1"; else fail "$1"; fi; }
# The client must fail, with the text of the refusal. A client that fails for another
# reason, such as a lost connection or a rejected key, refuses nothing.
refuses() {
  local out
  if ! out="$(client "$3" 2>&1)" && [[ "$out" == *"$2"* ]]; then
    pass "$1"
  else
    fail "$1"
    echo "  wanted a failure with: $2; got: $out" >&2
  fi
}
# No file under /tmp/out holds the text that the user must not read. Each command
# also copies a plain file, which proves that the transfer ran. Only regular files
# count, because a copied symlink points at a file of the client.
keeps_secret() {
  client "rm -rf /tmp/out; mkdir -p /tmp/out; $2" >/dev/null 2>&1 || true
  if ! client "grep -rqs -e alice-film /tmp/out"; then
    fail "$1 (the plain file did not arrive)"
  elif client "find /tmp/out -type f -exec cat {} + | grep -qs -e '$3'"; then
    fail "$1"
  else
    pass "$1"
  fi
}
sftp_batch() {
  printf '%s\n' "$2" | client "sftp $opts -P 2223 -b - $1@$server"
}
sftp_allows() { if sftp_batch "$1" "$3" >/dev/null 2>&1; then pass "$2"; else fail "$2"; fi; }
sftp_refuses() {
  refuses "$2" "$3" "echo '$4' | sftp $opts -P 2223 -b - $1@$server"
}

allows "rsync pulls a file" \
  "rsync -e '$rsh' alice@$server:movies/film.mkv /tmp/film && grep -q alice-film /tmp/film"
refuses "rsync refuses a push" "sending to read-only server is not allowed" \
  "echo x >/tmp/new && rsync -e '$rsh' /tmp/new alice@$server:movies/new"
refuses "rsync refuses --remove-source-files" "option --remove-source-files has been disabled" \
  "mkdir -p /tmp/r && rsync -e '$rsh' --remove-source-files alice@$server:movies/film.mkv /tmp/r/"
refuses "rsync refuses a .. path" "do not use .. in arg" \
  "rsync -e '$rsh' alice@$server:../bob/movies/secret /tmp/secret"
refuses "the rsync port refuses a command" "SSH_ORIGINAL_COMMAND does not run rsync" "ssh $opts -p 2222 alice@$server id"
refuses "the SFTP port refuses a command" "allows sftp connections only" "ssh $opts -p 2223 alice@$server id"
refuses "the rsync port refuses SFTP" "Connection closed" "echo ls | sftp $opts -P 2222 -b - alice@$server"

sftp_allows alice "SFTP gets a file" "get movies/film.mkv /tmp/sftp-film"
sftp_refuses alice "SFTP refuses a put" "Permission denied" "put /ck/id.pub movies/new"
sftp_refuses alice "SFTP refuses a delete" "Permission denied" "rm movies/film.mkv"
sftp_refuses alice "SFTP refuses a file outside the folder" "not found" "get /etc/passwd /tmp/passwd"

for port in 2222 2223; do
  refuses "port $port refuses a local forward" "administratively prohibited" \
    "ssh -o LogLevel=INFO $opts -p $port -o ExitOnForwardFailure=yes -N -L 9000:127.0.0.1:2222 alice@$server & p=\$!; sleep 2; (echo | nc -w 2 127.0.0.1 9000 | grep -q SSH); r=\$?; kill \$p 2>/dev/null; exit \$r"
  refuses "port $port refuses a remote forward" "remote port forwarding failed" \
    "ssh $opts -p $port -o ExitOnForwardFailure=yes -N -R 9001:127.0.0.1:22 alice@$server & p=\$!; sleep 2; kill \$p 2>/dev/null"
done

# The server refuses each option that makes rsync follow a symlink on its side.
for option in -L -k --copy-unsafe-links; do
  refuses "rsync refuses $option" "option $option has been disabled" \
    "rsync -e '$rsh' -r $option alice@$server:movies/ /tmp/opt/"
done

for target in to-bob:bob-secret to-passwd:root:x:; do
  link="${target%%:*}"
  text="${target#*:}"
  keeps_secret "rsync -a does not follow $link" \
    "rsync -e '$rsh' -a alice@$server:movies/ /tmp/out/" "$text"
  keeps_secret "SFTP does not follow $link" \
    "printf '%s\\n' 'get movies/film.mkv /tmp/out/film' 'get movies/$link /tmp/out/f' | sftp $opts -P 2223 -b - alice@$server" "$text"
done

refuses "a password login is refused" "Permission denied (publickey" \
  "ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o PubkeyAuthentication=no -o BatchMode=yes -p 2222 alice@$server true"

sftp_allows carol "a user with no folder sees an empty list" "ls"

if ((failures > 0)); then
  docker logs "$server" 2>&1 | tail -n 20 >&2
  echo "$failures check(s) failed" >&2
  exit 1
fi
echo "all checks passed"
