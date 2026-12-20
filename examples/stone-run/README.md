# Stone Run · Bevy and the Infuser Web SDK

Reach the flag with Step, Leap, Step, Leap, Step. Use X and Z, or tap the
buttons. P pauses. The two gaps return you to the start.

## Build and test

From this directory, use Rust 1.89 or later and the Infuser publisher on PATH.

```sh
rustup target add wasm32-unknown-unknown
cargo build --release --locked --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/infuser_bevy_check.wasm web/run.wasm
infuser sdk check . --offline
infuser sdk sandbox .
```

Open the loopback URL. Launch as River, move once, then lose a save reply in
the sandbox and leap. Choose **Reload saved position** after restoring service.
You should land on stone 3. Launch as a guest for an empty run, then as River
to recover the saved position. With Chromium and Playwright installed, use
`infuser sdk check . --offline --playtest` for an automated startup check.

## Follow the code

- [Project settings](infuser.game.json) select the Web export and target 1.
  Check [host policy](../../docs/sdk/README.md#choose-the-target) before publishing.
- [The simulation](src/lib.rs) runs one Bevy ECS system per turn and exports a
  single function. It has no graphics backend or network dependencies. For a
  full Bevy app keep your existing world and renderer.
- [The browser shell](web/game.js) awaits the launch and loads Wasm from the
  same origin. Only a confirmed save supplies the next position. A failed read
  or ambiguous write disables movement until the player reloads progress.
  The first usable screen can be the retry screen.
- For your **own** game follow the [connection checklist](../../docs/agents.md#connect-once).
  After rebuilding, use `infuser publish .local/GAME.credentials.json .`
  from that project. Only the contents of `web/` are part of this Web export.
