#!/bin/sh
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
VMDIR=/var/lib/moat-dev
case "${1:-}" in
    start)
        "$ROOT/scripts/vm.sh" true
        docker rm -f moat-dev-daemon >/dev/null 2>&1 || true
        shift
        docker run -d --name moat-dev-daemon --privileged --pid=host --cgroupns=host alpine:3.20 \
            nsenter -t 1 -m -u -i -n -p -- env PATH=$VMDIR/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin MOAT_ROOT=$VMDIR/root \
            sh -c 'umask 077; exec moat daemon --listen 127.0.0.1:18080 "$@"' moat "$@" >/dev/null
        sleep 2
        docker logs moat-dev-daemon
        ;;
    stop)
        docker rm -f moat-dev-daemon >/dev/null 2>&1 || true
        ;;
    logs)
        docker logs moat-dev-daemon
        ;;
    token)
        "$ROOT/scripts/vm.sh" moat token
        ;;
    *)
        echo "usage: $0 start [daemon args] | stop | logs | token" >&2
        exit 1
        ;;
esac
