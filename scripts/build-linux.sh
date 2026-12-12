#!/bin/sh
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
docker volume create moat-cargo >/dev/null
docker volume create moat-target >/dev/null
docker run --rm \
    -v "$ROOT":/src:ro \
    -v moat-cargo:/usr/local/cargo/registry \
    -v moat-target:/target \
    -v "$ROOT/target/linux":/out \
    -w /src \
    -e CARGO_TARGET_DIR=/target \
    rust:1-alpine sh -c 'apk add -q --no-cache musl-dev >/dev/null && cargo build --release --locked -q && cp /target/release/moat /out/moat'
echo "$ROOT/target/linux/moat"
