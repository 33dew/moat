#!/bin/sh
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
docker run --rm \
    -v "$ROOT":/src:ro \
    -v moat-cargo:/usr/local/cargo/registry \
    -v moat-target:/target \
    -w /src \
    -e CARGO_TARGET_DIR=/target \
    rust:1-alpine sh -c 'apk add -q --no-cache musl-dev >/dev/null && rustup component add clippy >/dev/null 2>&1; cargo clippy -q --locked --all-targets -- -D warnings 2>&1 && cargo test -q 2>&1 | grep -E "test result|FAILED|panicked|error"'
