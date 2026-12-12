#!/bin/sh
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
VMDIR=/var/lib/moat-dev
docker run --rm -v "$VMDIR":/vm -v "$ROOT/target/linux":/bin-src:ro -v "$ROOT/tests":/tests:ro alpine:3.20 \
    sh -c 'mkdir -p /vm/bin && cp /bin-src/moat /vm/bin/moat && rm -rf /vm/tests && cp -r /tests /vm/tests'
exec docker run --rm -i --privileged --pid=host --cgroupns=host alpine:3.20 \
    nsenter -t 1 -m -u -i -n -p -- env PATH=$VMDIR/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin MOAT_ROOT=$VMDIR/root "$@"
