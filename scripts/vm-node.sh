#!/bin/sh
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
exec docker run --rm -i --network host -v "$ROOT/tests":/tests:ro -v "$ROOT/sdk/ts/dist":/sdk:ro -e MOAT_TOKEN -e MOAT_URL=http://127.0.0.1:18080 node:22-alpine node "$@"
