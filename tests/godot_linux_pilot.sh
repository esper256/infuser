#!/usr/bin/env bash
# Disposable Godot 4.6.3 export pair and Play runner. Pass preview for the legacy launch file.
set -eu
godot --headless --path examples/godot-web --script "$PWD/tests/godot_host_requests.gd"
cargo build --manifest-path desktop/Cargo.toml --locked --example acceptance
p=$(mktemp -d)
export INFUSER_FIXTURE_ROOT="$p" INFUSER_GODOT_TARGET=1
cleanup() {
    if [ -n "${fixture:-}" ]; then kill "$fixture" 2>/dev/null || true; wait "$fixture" || true; fi
    rm -rf "$p"
}
trap cleanup EXIT
touch "$p/disposable"
if [ "${1:-}" != preview ]; then
    cargo build --locked --no-default-features --features sdk-pilot --example godot_fixture
    cp target/debug/examples/godot_fixture "$p/dormant"
fi
cargo build --locked --features sdk-stable --example godot_fixture
cp target/debug/examples/godot_fixture "$p/enabled"
mkdir "$p/proj" "$p/game" "$p/web" "$p/godot"
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=games.localhost \
    -addext 'subjectAltName=DNS:games.localhost,DNS:*.games.localhost' \
    -addext 'basicConstraints=critical,CA:FALSE' -keyout "$p/godot/native-key.pem" \
    -out "$p/godot/native-ca.pem" >/dev/null 2>&1
cp -r examples/godot-web/addons "$p/proj/"
cp examples/godot-existing/{record.gd,infuser.game.json} tests/godot_native_probe.gd "$p/proj/"
sed '/^\[preset.1\]/,$d' tests/fixtures/godot-pipe/export_presets.cfg > "$p/proj/export_presets.cfg"
sed 's/preset.0/preset.1/g' examples/godot-web/export_presets.cfg >> "$p/proj/export_presets.cfg"
cat >"$p/proj/project.godot" <<'GODOT'
config_version=5
[application]
config/name="Infuser Acceptance"
run/main_scene="res://main.tscn"
[autoload]
Infuser="*res://addons/infuser/infuser.gd"
InfuserProgress="*res://record.gd"
Acceptance="*res://godot_native_probe.gd"
[display]
display_server/driver.linuxbsd="headless"
[rendering]
renderer/rendering_method="gl_compatibility"
GODOT
printf 'extends Node\nvar score := 0\n' >"$p/proj/main.gd"
cat >"$p/proj/main.tscn" <<'GODOT'
[gd_scene format=3]

[ext_resource path="res://main.gd" type="Script" id="1"]
[node name="Node" type="Node"]
script = ExtResource("1")

[node name="HUD" type="CanvasLayer" parent="."]

[node name="StartButton" type="Button" parent="HUD"]
GODOT
if [ "${1:-}" = preview ]; then
    export INFUSER_GODOT_TARGET=preview
    cp "$p/godot/native-ca.pem" "$p/proj/ca.pem"
    sed -i '0,/include_filter=""/s//include_filter="*.pem"/' "$p/proj/export_presets.cfg"
    printf '[network]\ntls/certificate_bundle_override="res://ca.pem"\n' >> "$p/proj/project.godot"
    echo '<!doctype html>' > "$p/web/index.html"
else
    node --input-type=module - "$p/proj/infuser.game.json" <<'JS'
import fs from 'node:fs';
const path = process.argv[2], manifest = JSON.parse(fs.readFileSync(path));
manifest.sdk = JSON.parse(fs.readFileSync('tests/fixtures/sdk-target-1/lantern-sdk.json'));
fs.writeFileSync(path, JSON.stringify(manifest));
JS
    godot --headless --path "$p/proj" --export-release Web "$p/web/index.html" >/dev/null
fi
godot --headless --path "$p/proj" --export-release Linux "$p/game/probe.x86_64" >/dev/null
run_host() {
    local binary=$1 phase=$2
    shift 2
    "$binary" "$p/web" --project "$p/proj" --domain games.localhost --native-linux "$p/game" "$@" >"$p/$phase.log" & fixture=$!
    timeout 60 bash -c 'tail -n +1 -f "$1" | grep -m 1 "fixture ready"' _ "$p/$phase.log"
    INFUSER_RECORDS="$phase" NODE_OPTIONS=--dns-result-order=ipv4first node tests/godot_native_journey.mjs
    kill "$fixture"
    wait "$fixture" || true
    fixture=
}
if [ "$INFUSER_GODOT_TARGET" = preview ]; then
    run_host "$p/enabled" preview
else
    run_host "$p/dormant" off
    # Hash what the host actually served, including the verified Linux ZIP.
    (cd "$p/state/content" && find . -type f -exec sha256sum {} + > "$p/digests")
    run_host "$p/enabled" on --resume
    (cd "$p/state/content" && sha256sum --check --quiet "$p/digests")
    echo "Game files unchanged across the host upgrade."
fi
