#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
arch=${SERVER_ARCH:-$(uname -m)}
case "$arch" in
  aarch64) platform=linux-arm64 ;;
  x86_64) platform=linux-x86_64 ;;
  *) echo "Set SERVER_ARCH to aarch64 or x86_64" >&2; exit 1 ;;
esac
target="$arch-unknown-linux-musl"
if [[ $(uname -s) == Linux && $arch == "$(uname -m)" ]]; then
  cc="CC_${arch}_unknown_linux_musl"
  export "$cc=${!cc:-gcc}"
fi
cargo rustc --release --locked --lib --crate-type cdylib --target wasm32-unknown-unknown
cargo build --release --locked --bin sun-vault --target "$target"
# Replace the generated export only after all files and settings are ready.
stage=$(mktemp -d .dist.XXXXXXXX)
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/server-dist"
cp -R web "$stage/web"
cp --remove-destination target/wasm32-unknown-unknown/release/sun_vault.wasm "$stage/web/rules.wasm"
cp "target/$target/release/sun-vault" "$stage/server-dist/duel"
jq -e --arg platform "$platform" '.server.platform = $platform' infuser.game.json > "$stage/infuser.game.json"
rm -rf dist
mv "$stage" dist
echo "Built $platform server and Web client in examples/sun-vault/dist"
