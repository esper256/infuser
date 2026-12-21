#!/usr/bin/env bash
# Build from local trusted files only. Print the immutable image ID.
set -euo pipefail
cd "$(dirname "$0")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
rustc --edition 2024 --target x86_64-unknown-linux-musl -O -C strip=symbols guard.rs -o "$work/guard"
cp Dockerfile /etc/ssl/certs/ca-certificates.crt "$work/"
docker build --network none --pull=false --iidfile "$work/id" "$work" >&2
cat "$work/id"
echo
