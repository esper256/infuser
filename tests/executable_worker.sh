#!/usr/bin/env bash
set -euo pipefail
work=$(mktemp -d)
base=$(bash deploy/executable-base/build.sh)
trap 'rm -rf "$work"' EXIT
cc -static -o "$work/server" tests/fixtures/executable/smoke.c
echo '{"proxies":{"default":{"httpProxy":"http://private:secret@invalid.example/"}}}' > "$work/config.json"
DOCKER_CONFIG="$work" INFUSER_PARENT_SENTINEL=private INFUSER_TEST_EXECUTABLE_BASE="$base" INFUSER_TEST_STATIC_SERVER="$work/server" \
    cargo test --locked --test executable_worker -- --ignored --nocapture --test-threads=1
DOCKER_CONFIG="$work" INFUSER_PARENT_SENTINEL=private INFUSER_TEST_EXECUTABLE_BASE="$base" INFUSER_TEST_STATIC_SERVER="$work/server" \
    node tests/executable_sandbox.mjs
