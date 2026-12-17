#!/usr/bin/env bash
set -eu
SDK_TEST_DIR=$(mktemp -d)
export SDK_TEST_DIR
trap 'rm -rf "$SDK_TEST_DIR"' EXIT
touch "$SDK_TEST_DIR/disposable"
# Run the production-CSP browser and starter checks against the same release.
cargo test --locked --test compatibility_journey -- --nocapture
for phase in publish upgrade pause rollback reenable refuse; do
    SDK_TEST_PHASE=$phase cargo test --locked --test compatibility_journey changeover -- --ignored --exact --nocapture
done
