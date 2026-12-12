#!/bin/sh
set -eu
docker run --rm -v /var/lib/moat-dev:/vm alpine:3.20 sh -ec '
    apk add -q --no-cache iproute2-tc >/dev/null
    mkdir -p /vm/tools /vm/bin
    cp /sbin/tc /vm/tools/tc
    for lib in $(ldd /sbin/tc | awk "{print \$3}" | grep ^/); do cp -L "$lib" /vm/tools/; done
    cp -L /lib/ld-musl-*.so.1 /vm/tools/
    LD=$(basename /lib/ld-musl-*.so.1)
    printf "#!/bin/sh\nexec /var/lib/moat-dev/tools/%s --library-path /var/lib/moat-dev/tools /var/lib/moat-dev/tools/tc \"\$@\"\n" "$LD" > /vm/bin/tc
    chmod 755 /vm/bin/tc
'
echo "tc installed in the Docker Desktop VM at /var/lib/moat-dev/bin/tc"
