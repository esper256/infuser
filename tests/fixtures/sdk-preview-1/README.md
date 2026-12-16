# Frozen SDK 1 preview

These are the browser and server modules at `79fc77d5c27192031b36688d9ebb0974d4ba0edf`,
before target levels. The browser directory copies `sdk/v1` plus
`web/gamepad-layout.js` as the hosted `gamepads.js`. The server directory
copies `sdk/server`. Keep these bytes unchanged. Add a new fixture for each
additional baseline.

The compatibility journey loads the old client and a mixed graph with the
old entry point and today's served dependencies against a disposable host.
The connection verifier tests also exercise the copied Node verifier.

## Frozen Lantern Lake Web export

Godot 4.6.3 stable, Web release, threads disabled. The .pck contains the
original game and bridge. The engine runtime comes unchanged from the
official export templates. The restore script verifies every file against
the original export before writing a new directory. No game source or
Godot editor is needed.

```sh
python3 tests/restore_godot_fixture.py /path/to/4.6.3.stable/web_nothreads_release.zip .local/frozen-web
cargo run --locked --example godot_fixture -- .local/frozen-web --project tests/fixtures/sdk-preview-1/godot
```

Use the [disposable TLS setup and browser journey](../../../docs/developer-testing.md#godot-web-example).
