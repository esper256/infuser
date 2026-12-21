#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
cargo rustc --release --locked --lib --crate-type cdylib --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/sun_vault.wasm web/rules.wasm
CC_x86_64_unknown_linux_musl=${CC_x86_64_unknown_linux_musl:-gcc} \
  cargo build --release --locked --bin sun-vault --target x86_64-unknown-linux-musl
mkdir -p server-dist
cp target/x86_64-unknown-linux-musl/release/sun-vault server-dist/duel
