#!/bin/sh
set -u
apk add -q --no-cache openssh-client sshpass curl >/dev/null
API=${MOAT_URL:-http://127.0.0.1:18080}
HOST=${SFTP_HOST:-127.0.0.1}
PORT=${SFTP_PORT:-2022}
ID=t-sftp
PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); echo "  PASS  $1: $2"; }
bad() { FAIL=$((FAIL + 1)); echo "  FAIL  $1: $2"; }
api() { curl -s -H "authorization: Bearer $MOAT_TOKEN" -H 'content-type: application/json' "$@"; }
token() { api -X POST "$API/api/servers/$ID/tokens" -d "{\"scopes\":[$1],\"ttl\":120}" | sed 's/.*"token":"\([^"]*\)".*/\1/'; }
SSHOPTS="-P $PORT -oStrictHostKeyChecking=no -oUserKnownHostsFile=/dev/null -oBatchMode=no -oLogLevel=ERROR"
run() {
    pw=$1; user=$2; shift 2
    printf '%s\n' "$@" > /tmp/batch
    sshpass -p "$pw" sftp $SSHOPTS -b /tmp/batch "$user@$HOST" 2>&1
}

echo "== moat SFTP tests against $HOST:$PORT"
api -X DELETE "$API/api/servers/$ID" >/dev/null
api -X POST "$API/api/servers" -d '{"id":"'$ID'","image":"alpine:3.20","cmd":["sleep","infinity"],"limits":{"memory":"64M","disk":"64M"},"install":{"image":"alpine:3.20","script":"echo hi > hello.txt; ln -s /var/lib/moat-dev/root/config.json token-leak; ln -s /etc/shadow shadow"}}' >/dev/null
for i in $(seq 1 120); do
    api "$API/api/servers/$ID" | grep -q '"installed":true' && break
    sleep 0.5
done

RW=$(token '"files"')
RO=$(token '"files.read"')
CON=$(token '"console"')
head -c 2000000 /dev/urandom > /tmp/up.bin

out=$(run "$RW" "panel.$ID" "put /tmp/up.bin up.bin" "get up.bin /tmp/down.bin" "ls -l")
if cmp -s /tmp/up.bin /tmp/down.bin && echo "$out" | grep -q hello.txt; then
    ok put-get "2 MB round-trip with a files token as password, user panel.$ID"
else
    bad put-get "$out"
fi

st=$(api "$API/api/servers/$ID/files/stat?path=/up.bin")
owner="$(echo "$st" | sed 's/.*"uid":\([0-9]*\).*/\1/'):$(echo "$st" | sed 's/.*"gid":\([0-9]*\).*/\1/')"
[ "$owner" = "1000:1000" ] && ok ownership "uploaded file owned by $owner" || bad ownership "owner $owner"

rm -f /tmp/leak /tmp/shadow
out=$(run "$RW" "$ID" "-get token-leak /tmp/leak" "-get shadow /tmp/shadow" "cd /../../.." "ls")
if [ ! -s /tmp/leak ] && [ ! -s /tmp/shadow ] && echo "$out" | grep -q hello.txt && ! echo "$out" | grep -qw proc; then
    ok escape "symlinks to the node config and /etc/shadow unreadable, cd /../.. stays in the server root"
else
    bad escape "$out"
fi

out=$(run "$RO" "$ID" "get hello.txt /tmp/hello" "-put /tmp/up.bin ro.bin")
if [ "$(cat /tmp/hello 2>/dev/null)" = "hi" ] && echo "$out" | grep -qi "denied\|failure"; then
    ok read-only "files.read token can download, upload refused"
else
    bad read-only "$out"
fi

out1=$(run "wrong-password" "$ID" "ls")
out2=$(run "$CON" "$ID" "ls")
out3=$(run "$RW" "other-server" "ls")
if echo "$out1$out2$out3" | grep -q hello.txt; then
    bad auth "$out1 / $out2 / $out3"
else
    ok auth "wrong password, console-only token and token for another server rejected"
fi

shell=$(sshpass -p "$RW" ssh -p $PORT -oStrictHostKeyChecking=no -oUserKnownHostsFile=/dev/null -oLogLevel=ERROR "$ID@$HOST" id 2>&1)
if echo "$shell" | grep -q 'uid='; then bad no-shell "$shell"; else ok no-shell "exec and shell requests refused"; fi

head -c 100000000 /dev/zero > /tmp/big.bin
out=$(run "$RW" "$ID" "put /tmp/big.bin big.bin")
used=$(api "$API/api/servers/$ID" | sed 's/.*"usage":{"disk":\([0-9]*\).*/\1/')
if echo "$out" | grep -qi "quota\|failure\|error"; then
    ok quota "100 MB put into 64 MB disk refused ($((used / 1048576)) MB used)"
else
    bad quota "$out"
fi

(sleep 6; echo ls) | sshpass -p "$RW" sftp $SSHOPTS "$ID@$HOST" >/dev/null 2>&1 &
sleep 2
del=$(api -o /dev/null -w '%{http_code}' -X DELETE "$API/api/servers/$ID")
[ "$del" = "204" ] && ok delete-with-session "server deleted while an SFTP session was open" || bad delete-with-session "$del"
wait

api -X POST "$API/api/servers" -d '{"id":"'$ID'","image":"alpine:3.20","cmd":["sleep","infinity"],"limits":{"memory":"64M","disk":"64M"}}' >/dev/null
before=$(run "$MOAT_TOKEN" "$ID" "pwd" | grep -c "Remote working directory")
for i in $(seq 1 11); do run "wrong-password-$i" "$ID" "pwd" >/dev/null; done
after=$(run "$MOAT_TOKEN" "$ID" "pwd")
if [ "$before" = 1 ] && ! echo "$after" | grep -q "Remote working directory"; then
    ok brute-force "after 10 wrong passwords the address is blocked, even the right password is refused for 15 min"
else
    bad brute-force "before=$before after=$after"
fi
api -X DELETE "$API/api/servers/$ID" >/dev/null

echo "== summary: $PASS passed, $FAIL failed"
[ "$FAIL" = 0 ]
