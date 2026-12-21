#!/usr/bin/env bash
# Build from local trusted files only. Print the immutable image ID.
set -euo pipefail
cd "$(dirname "$0")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
case "$(uname -s)-$(uname -m)" in
  Linux-aarch64) platform=linux/arm64 ;;
  Linux-x86_64) platform=linux/amd64 ;;
  *) echo "Build the executable base on Linux ARM64 or x86-64" >&2; exit 1 ;;
esac
rustc --edition 2024 --target "$(uname -m)-unknown-linux-musl" -O -C strip=symbols guard.rs -o "$work/guard"
cp Dockerfile /etc/ssl/certs/ca-certificates.crt "$work/"
docker build --platform "$platform" --network none --pull=false --iidfile "$work/id" "$work" >&2
cat "$work/id"
echo
