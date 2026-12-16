#!/usr/bin/env bash
set -eu
SDK_TEST_DIR=$(mktemp -d)
export SDK_TEST_DIR
trap 'rm -rf "$SDK_TEST_DIR"' EXIT
touch "$SDK_TEST_DIR/disposable"
run_host() {
    SDK_TEST_PHASE=$1 cargo test --locked --no-default-features --test compatibility_journey --features "$2" -- --include-ignored --nocapture
}
run_host publish sdk-pilot
run_host upgrade sdk-stable
run_host pause sdk-stable
run_host rollback sdk-pilot
run_host reenable sdk-stable
run_host refuse ''
