#!/bin/sh
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
PASS=0
FAIL=0
RESULTS=""
LOGROOT=${DOCKER_ROOT:-/var/lib/docker}

ok() { PASS=$((PASS + 1)); RESULTS="$RESULTS\n  PASS  $1: $2"; echo "  PASS  $1: $2"; }
bad() { FAIL=$((FAIL + 1)); RESULTS="$RESULTS\n  FAIL  $1: $2"; echo "  FAIL  $1: $2"; }
host_used_mb() { df -m "$MOAT_ROOT" | awk 'NR==2 {print $3}'; }
cid() { sed -n 's/.*"container_id": "\([0-9a-f]*\)".*/\1/p' "$MOAT_ROOT/servers/$1.json"; }
cg() { moat status "$1" | awk '$1=="cgroup" {print $2}'; }
cleanup() { moat rm "$1" >/dev/null 2>&1 || true; }

run_server() {
    id=$1; shift
    cleanup "$id"
    moat create "$id" "$@" >/dev/null || { bad "$id" "create failed"; return 1; }
}

echo "== moat abuse tests (root: $MOAT_ROOT)"
moat check | grep -E "disk quota|io limits"
START_USED=$(host_used_mb)

echo "-- disk-fill: the 2 GB writer against a 256M quota"
if run_server t-fill --image node:22-alpine --disk 256M --memory 256M -- node fill.js; then
    before=$(host_used_mb)
    d=$(moat path t-fill); cp "$HERE/payloads/fill.js" "$d/"; chown 1000:1000 "$d/fill.js"
    moat start t-fill >/dev/null; w=$(moat wait t-fill --timeout 120)
    after=$(host_used_mb)
    log=$(moat logs t-fill --tail 5 | tr '\r' '\n' | grep -E "BLAD|ZAPISANO" | tail -1)
    used=$(moat status t-fill | awk '$1=="disk" {print $2, $3}')
    case "$log" in *ENOSPC*|*EDQUOT*) ok disk-fill "stopped by the kernel: '$log', server disk $used, host grew $((after - before)) MB during the run" ;; *) bad disk-fill "writer was not stopped: $w / $log" ;; esac
    backend=$(moat status t-fill | awk '$1=="backend" {print $2}')
    if [ "$backend" = Project ]; then
        [ $((after - before)) -le 264 ] && ok disk-host "project quota: the host grew only by the quota (+$((after - before)) MB for a 256 MB disk)" || bad disk-host "host disk grew $((after - before)) MB with a 256 MB quota"
    else
        [ $((after - before)) -le 8 ] && ok disk-prealloc "quota space was reserved up front (host +$((after - before)) MB while writing)" || bad disk-prealloc "host disk grew $((after - before)) MB while writing"
    fi
    cleanup t-fill
fi

echo "-- tmp-fill: /tmp is a tmpfs capped at 32M"
if run_server t-tmp --image alpine:3.20 --tmp 32M --memory 256M -- sh -c 'dd if=/dev/zero of=/tmp/x bs=1M count=200 2>&1 | tail -1; ls -l /tmp/x | awk "{print \"size=\" \$5}"'; then
    moat start t-tmp >/dev/null; moat wait t-tmp --timeout 60 >/dev/null
    out=$(moat logs t-tmp --tail 5 | tr '\n' ' ')
    sz=$(echo "$out" | sed -n 's/.*size=\([0-9]*\).*/\1/p')
    [ -n "$sz" ] && [ "$sz" -le $((32 * 1048576)) ] && ok tmp-fill "/tmp stopped at $((sz / 1048576)) MB" || bad tmp-fill "$out"
    cleanup t-tmp
fi

echo "-- rootfs: the image filesystem is read-only"
if run_server t-ro --image alpine:3.20 -- sh -c 'for p in /etc/pwned /usr/bin/pwned /pwned /var/pwned; do touch $p 2>/dev/null && echo "wrote $p"; done; echo checked'; then
    moat start t-ro >/dev/null; moat wait t-ro --timeout 30 >/dev/null
    out=$(moat logs t-ro --tail 10)
    case "$out" in *wrote*) bad rootfs "$(echo "$out" | grep wrote | tr '\n' ' ')" ;; *checked*) ok rootfs "writes outside the data dir and /tmp are refused" ;; *) bad rootfs "$out" ;; esac
    cleanup t-ro
fi

echo "-- inodes: 2000 inode quota against a file spammer"
if run_server t-inodes --image alpine:3.20 --inodes 2000 -- sh -c 'i=0; while touch f$i 2>/dev/null; do i=$((i+1)); [ $i -ge 100000 ] && break; done; echo created=$i'; then
    moat start t-inodes >/dev/null; moat wait t-inodes --timeout 180 >/dev/null
    n=$(moat logs t-inodes --tail 3 | sed -n 's/created=//p')
    lim=$(moat status t-inodes | awk '$1=="inodes" {print $4}')
    [ -n "$n" ] && [ -n "$lim" ] && [ "$n" -lt "$lim" ] && ok inodes "stopped after $n files (limit $lim)" || bad inodes "created=$n limit=$lim"
    cleanup t-inodes
fi

echo "-- log-spam: stdout flood against a 5M log cap"
if run_server t-log --image alpine:3.20 --log 5M -- sh -c 'timeout 15 yes "$(printf %0200d 0)" ; echo end'; then
    moat start t-log >/dev/null; moat wait t-log --timeout 60 >/dev/null
    c=$(cid t-log)
    sz=$(du -sk "$LOGROOT/containers/$c" 2>/dev/null | awk '{print $1}')
    [ -n "$sz" ] && [ "$sz" -le 6144 ] && ok log-spam "container log dir is $((sz / 1024)) MB after 15 s of flooding" || bad log-spam "log dir ${sz:-?} KB"
    cleanup t-log
fi

echo "-- fork-bomb: 64 pids"
if run_server t-fork --image alpine:3.20 --pids 64 -- sh -c 'b(){ b | b & }; b; sleep 60'; then
    moat start t-fork >/dev/null; sleep 6
    g=$(cg t-fork)
    cur=$(cat "$g/pids.peak" 2>/dev/null || cat "$g/pids.current" 2>/dev/null); hits=$(awk '/^max/ {print $2}' "$g/pids.events" 2>/dev/null)
    t0=$(date +%s); sh -c 'true'; ls / >/dev/null; t1=$(date +%s)
    [ -n "$cur" ] && [ "$cur" -le 64 ] && ok fork-bomb "peaked at $cur pids, $hits forks refused, host responsive ($((t1 - t0)) s)" || bad fork-bomb "pids.current=${cur:-?}"
    moat kill t-fork >/dev/null 2>&1; cleanup t-fork
fi

echo "-- memory: allocate until death with 128M"
if run_server t-mem --image node:22-alpine --memory 128M -- node -e 'const a=[]; for(;;){ a.push(Buffer.alloc(16<<20, 1)); }'; then
    moat start t-mem >/dev/null; w=$(moat wait t-mem --timeout 60)
    case "$w" in *oom=true*) ok memory "OOM-killed inside its own cgroup ($w)" ;; *) bad memory "$w" ;; esac
    cleanup t-mem
fi

echo "-- cpu: 4 busy loops with --cpu 0.5"
if run_server t-cpu --image alpine:3.20 --cpu 0.5 -- sh -c 'for i in 1 2 3 4; do (while :; do :; done) & done; sleep 60'; then
    moat start t-cpu >/dev/null; sleep 2
    g=$(cg t-cpu)
    u0=$(awk '/^usage_usec/ {print $2}' "$g/cpu.stat"); sleep 5; u1=$(awk '/^usage_usec/ {print $2}' "$g/cpu.stat")
    cores=$(awk -v a="$u0" -v b="$u1" 'BEGIN { printf "%.2f", (b - a) / 5000000 }')
    [ -n "$u0" ] && [ -n "$u1" ] && awk -v c="$cores" 'BEGIN { exit !(c > 0.3 && c <= 0.6) }' && ok cpu "used $cores cores with 4 spinning processes" || bad cpu "used $cores cores"
    moat kill t-cpu >/dev/null 2>&1; cleanup t-cpu
fi

echo "-- io: buffered writes with --io-write 10M"
if run_server t-io --image alpine:3.20 --disk 256M --io-write 10M -- sh -c 's=$(date +%s); dd if=/dev/zero of=big bs=1M count=100 conv=fsync 2>/dev/null; e=$(date +%s); echo elapsed=$((e - s))'; then
    moat start t-io >/dev/null; moat wait t-io --timeout 120 >/dev/null
    el=$(moat logs t-io --tail 2 | sed -n 's/elapsed=//p')
    [ -n "$el" ] && [ "$el" -ge 8 ] && ok io "100 MB took $el s (about $((100 / el)) MB/s)" || bad io "elapsed=${el:-?} s"
    cleanup t-io
fi

END_USED=$(host_used_mb)
echo
echo "== summary: $PASS passed, $FAIL failed; host disk before $START_USED MB, after $END_USED MB"
printf "$RESULTS\n"
[ "$FAIL" -eq 0 ]
