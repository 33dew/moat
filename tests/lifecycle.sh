#!/bin/sh
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
PASS=0
FAIL=0
RESULTS=""

ok() { PASS=$((PASS + 1)); RESULTS="$RESULTS\n  PASS  $1: $2"; echo "  PASS  $1: $2"; }
bad() { FAIL=$((FAIL + 1)); RESULTS="$RESULTS\n  FAIL  $1: $2"; echo "  FAIL  $1: $2"; }
field() { moat status "$1" | awk -v k="$2" '$1==k { $1=""; sub(/^ /, ""); print }'; }
cid() { sed -n 's/.*"container_id": "\([0-9a-f]*\)".*/\1/p' "$MOAT_ROOT/servers/$1.json"; }
wait_log() { i=0; while [ $i -lt 40 ]; do moat logs "$1" --tail 50 | grep -q "$2" && return 0; sleep 0.25; i=$((i + 1)); done; return 1; }
wait_state() { i=0; while [ $i -lt 80 ]; do field "$1" state | grep -q "^$2" && return 0; sleep 0.25; i=$((i + 1)); done; return 1; }

ID=t-life
moat rm $ID >/dev/null 2>&1
moat rm t-badinst >/dev/null 2>&1

echo "-- install: script runs in a limited container and prepares the server"
if moat create $ID --image node:22-alpine --disk 64M --memory 128M --install-image alpine:3.20 --install-script "$HERE/payloads/install.sh" --stop-command stop --stop-timeout 10 -- node server.js >/dev/null; then
    d=$(moat path $ID)
    owner=$(stat -c %u:%g "$d/server.js" 2>/dev/null)
    [ "$(field $ID installed)" = "true" ] && [ -f "$d/server.js" ] && [ "$owner" = "1000:1000" ] && grep -q "install finished" "$MOAT_ROOT/logs/$ID-install.log" \
        && ok install "files written as $owner, log saved" || bad install "installed=$(field $ID installed) owner=$owner"
else
    bad install "create failed"
fi

echo "-- failed install: nothing is left behind"
if moat create t-badinst --image node:22-alpine --disk 32M --install-image alpine:3.20 --install-script "$HERE/payloads/install-fail.sh" -- true >/dev/null 2>&1; then
    bad install-fail "create succeeded"; moat rm t-badinst >/dev/null 2>&1
else
    [ ! -e "$MOAT_ROOT/servers/t-badinst.json" ] && [ ! -e "$MOAT_ROOT/images/t-badinst.img" ] && ok install-fail "create reported the error and cleaned up" || bad install-fail "leftovers found"
fi

echo "-- console: commands reach the server's stdin"
moat start $ID >/dev/null
if wait_log $ID ready; then
    moat send $ID ping
    wait_log $ID pong && ok console "'ping' answered with 'pong'" || bad console "no pong"
else
    bad console "server did not become ready"
fi

echo "-- graceful stop: stop command instead of a signal"
moat stop $ID >/dev/null
st=$(field $ID state)
case "$st" in *"exit 0"*) moat logs $ID --tail 5 | grep -q bye && ok stop-command "server printed 'bye' and exited 0" || bad stop-command "$st" ;; *) bad stop-command "$st" ;; esac

echo "-- crash restart: the daemon restarts crashed servers and gives up after 3 crashes"
moat daemon --no-api --max-crashes 3 --crash-window 120 > /tmp/moat-daemon.log 2>&1 &
DPID=$!
sleep 1
moat start $ID >/dev/null; wait_log $ID ready
c1=$(cid $ID)
moat send $ID crash
sleep 4
if wait_state $ID running && [ "$(field $ID crashes)" = "1" ]; then ok crash-restart "restarted after exit 3 (crash 1/3)"; else bad crash-restart "state=$(field $ID state) crashes=$(field $ID crashes)"; fi
wait_log $ID ready; moat send $ID crash; sleep 6; wait_state $ID running; wait_log $ID ready; moat send $ID crash; sleep 3
d=$(field $ID desired)
case "$d" in *crashed*) wait_state $ID exited && ok crash-limit "stopped restarting after 3 crashes ($d)" || bad crash-limit "still running" ;; *) bad crash-limit "desired=$d crashes=$(field $ID crashes)" ;; esac
kill $DPID 2>/dev/null; wait $DPID 2>/dev/null

echo "-- reboot: server process killed, disk unmounted, old loop device taken; daemon --once restores everything"
moat start $ID >/dev/null; wait_log $ID ready
moat_dir=$(moat path $ID)
mnt=$(dirname "$moat_dir")
old=$(awk -v m="$mnt" '$2==m {print $1}' /proc/mounts)
g=$(field $ID cgroup)
for p in $(cat "$g/cgroup.procs"); do kill -9 $p 2>/dev/null; done
wait_state $ID exited
umount "$mnt"
truncate -s 1M /tmp/moat-blocker.img
blocker=$(losetup -f --show /tmp/moat-blocker.img)
moat daemon --once > /tmp/moat-once.log 2>&1
src=$(awk -v m="$mnt" '$2==m {print $1}' /proc/mounts)
if wait_state $ID running && wait_log $ID ready && [ -f "$moat_dir/installed.txt" ] && [ -n "$src" ]; then
    ok reboot "remounted ($old -> $src), server running again, data intact"
else
    bad reboot "state=$(field $ID state) src=$src log=$(cat /tmp/moat-once.log)"
fi
io=$(field $ID io | awk '{print $2}')
[ "$io" = "$src" ] && [ "$src" != "$old" ] && ok io-device "io limits moved to the new loop device ($old -> $io)" || bad io-device "status io=$io mount=$src old=$old"
losetup -d "$blocker"; rm -f /tmp/moat-blocker.img

echo "-- live limits: memory and cpu change without a restart"
moat set $ID --memory 256M --cpu 0.5 >/dev/null
g=$(field $ID cgroup)
mem=$(cat "$g/memory.max" 2>/dev/null); cpu=$(cat "$g/cpu.max" 2>/dev/null)
[ "$mem" = "268435456" ] && [ "$cpu" = "50000 100000" ] && ok live-limits "memory.max=$mem cpu.max='$cpu' while running" || bad live-limits "memory.max=$mem cpu.max=$cpu"

echo "-- disk resize: grow while running, refuse to shrink while running, shrink when stopped"
moat set $ID --disk 128M >/dev/null && lim=$(field $ID disk) && case "$lim" in *"/ 1"[12]*MiB*) ok disk-grow "grown online: $lim" ;; *) bad disk-grow "$lim" ;; esac
moat set $ID --disk 48M >/dev/null 2>&1 && bad disk-shrink-running "shrink accepted while running" || ok disk-shrink-running "shrink refused while running"
moat stop $ID >/dev/null
if moat set $ID --disk 48M >/dev/null; then
    lim=$(field $ID disk)
    [ -f "$(moat path $ID)/installed.txt" ] && ok disk-shrink "shrunk offline to $lim, data intact" || bad disk-shrink "data lost"
else
    bad disk-shrink "shrink failed"
fi

echo "-- config change: a changed limit recreates the container on next start"
before=$(cid $ID)
moat set $ID --nofile 4096 >/dev/null
moat start $ID >/dev/null
after=$(cid $ID)
[ -n "$after" ] && [ "$before" != "$after" ] && wait_log $ID ready && ok recreate "container recreated with the new config" || bad recreate "before=$before after=$after"
moat stop $ID >/dev/null

moat rm $ID >/dev/null
[ ! -e "$MOAT_ROOT/servers/$ID.json" ] && ! grep -q "mounts/$ID " /proc/mounts && ok cleanup "rm removed state, mount and image" || bad cleanup "leftovers"

echo
echo "== summary: $PASS passed, $FAIL failed"
printf "$RESULTS\n"
[ "$FAIL" -eq 0 ]
