#!/bin/sh
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
S3CURL="docker run --rm --network host curlimages/curl:latest -s --aws-sigv4 aws:amz:us-east-1:s3 --user moattest:moattest-secret"
case "${1:-start}" in
    start)
        docker rm -f moat-s3 >/dev/null 2>&1 || true
        printf '%s' '{"identities":[{"name":"moat","credentials":[{"accessKey":"moattest","secretKey":"moattest-secret"}],"actions":["Admin","Read","Write","List","Tagging"]}]}' > /tmp/moat-s3.json
        docker run -d --name moat-s3 --network host -v /tmp/moat-s3.json:/s3.json:ro chrislusf/seaweedfs:latest \
            server -ip=127.0.0.1 -ip.bind=127.0.0.1 -master.port=19333 -volume.port=19080 -filer.port=19888 -s3 -s3.port=19000 -s3.config=/s3.json -dir=/data >/dev/null
        for i in $(seq 1 60); do
            code=$($S3CURL -o /dev/null -w '%{http_code}' -X PUT http://127.0.0.1:19000/moat-backups || true)
            [ "$code" = "200" ] || [ "$code" = "409" ] && break
            sleep 1
        done
        TOKEN=$("$ROOT/scripts/vm.sh" moat token | tail -1)
        "$ROOT/scripts/vm.sh" sh -c "printf '%s' '{\"token\":\"$TOKEN\",\"s3\":{\"endpoint\":\"http://127.0.0.1:19000\",\"bucket\":\"moat-backups\",\"access_key\":\"moattest\",\"secret_key\":\"moattest-secret\",\"prefix\":\"node1\"}}' > /var/lib/moat-dev/root/config.json"
        echo "S3 (SeaweedFS) on 127.0.0.1:19000, bucket moat-backups; s3 written to the dev config"
        ;;
    objects)
        $S3CURL "http://127.0.0.1:19000/moat-backups?list-type=2" | grep -o '<Key>[^<]*</Key>' || true
        ;;
    stop)
        docker rm -f moat-s3 >/dev/null 2>&1 || true
        TOKEN=$("$ROOT/scripts/vm.sh" moat token | tail -1)
        "$ROOT/scripts/vm.sh" sh -c "printf '%s' '{\"token\":\"$TOKEN\"}' > /var/lib/moat-dev/root/config.json"
        ;;
esac
