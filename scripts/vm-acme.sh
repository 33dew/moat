#!/bin/sh
set -eu
case "${1:-start}" in
    start)
        docker rm -f moat-pebble moat-challtestsrv >/dev/null 2>&1 || true
        cid=$(docker create ghcr.io/letsencrypt/pebble:latest)
        docker cp -q "$cid:/test/certs/pebble.minica.pem" - | docker run --rm -i -v /var/lib/moat-dev:/vm alpine:3.20 sh -c 'tar -xO > /vm/pebble.minica.pem'
        docker rm "$cid" >/dev/null
        docker run -d --name moat-challtestsrv --network host ghcr.io/letsencrypt/pebble-challtestsrv:latest \
            -defaultIPv4 127.0.0.1 -defaultIPv6 "" -dnsserver 127.0.0.1:8053 -http01 "" -https01 "" -tlsalpn01 "" -doh "" -management 127.0.0.1:8055 >/dev/null
        printf '{"pebble":{"listenAddress":"127.0.0.1:14000","managementListenAddress":"127.0.0.1:15000","certificate":"test/certs/localhost/cert.pem","privateKey":"test/certs/localhost/key.pem","httpPort":%s,"tlsPort":%s,"ocspResponderURL":"","externalAccountBindingRequired":false}}' "${HTTP_PORT:-18081}" "${HTTPS_PORT:-18443}" > /tmp/moat-pebble.json
        docker run -d --name moat-pebble --network host -e PEBBLE_VA_NOSLEEP=1 -v /tmp/moat-pebble.json:/cfg.json:ro ghcr.io/letsencrypt/pebble:latest -config /cfg.json -dnsserver 127.0.0.1:8053 >/dev/null
        sleep 1
        echo "pebble at https://127.0.0.1:14000/dir, CA in /var/lib/moat-dev/pebble.minica.pem"
        ;;
    stop)
        docker rm -f moat-pebble moat-challtestsrv >/dev/null 2>&1 || true
        ;;
esac
