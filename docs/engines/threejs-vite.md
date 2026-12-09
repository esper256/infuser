# Three.js / Vite: first-class browser publishing

Audience: game authors and their agents.

Use this recipe for existing Three.js/Vite or plain HTML/JavaScript games. Other
browser engines may produce compatible exports, but their adapters have not been
validated by this recipe.

**Creating a game?** Read this recipe for engine constraints, then return to the
[creation guide](../create-game.md). Skip connection and publishing commands for now.
**Integrating an existing game?** Start with the [publishing checklist](../agents.md),
connect once, then apply this recipe. Return to
[Explicit play modes](../agents.md#explicit-play-modes) and finish that checklist's
saves, artwork, publishing, and handoff steps.

## First publish

For new integrations, declare `"sdk":{"major":1,"api_major":1,
"required_capabilities":["identity.v1","saves.v1"]}` in `infuser.game.json`.
Read the [versioning contract](../sdk-versioning.md); this major is still preview.
Existing integrations may retain their legacy SDK until deliberately migrated.

Inspect `package.json`. Use the project's existing package manager to install
its locked dependencies. For a Vite project with its play modes declared in `infuser.game.json`:

```sh
npm ci
infuser publish /private/moon.credentials.json .
```

Infuser detects Vite, runs `npm run build`, uploads only `dist`, and publishes.
It does not change source files, the built `index.html`, or asset paths, and it
does not ask for a container. When the page is served for a hosted launch,
Infuser adds the SDK module. A game is served at its own origin's `/`, so
existing root-relative paths work.

For a different output directory, use `--web-dir build`. This means **already
built**: run the project's build first. A plain HTML/JS game can publish its
export folder directly. Use `--solo` only for an exclusively single-player game. Do not publish a source tree containing
private files. The CLI rejects symlinks and credential files; its export directory
should still contain only public game assets.

## Add cloud saves to the actual gameplay loop

The hosted page includes the SDK for session maintenance. Integrate the game's real save
and load operations as well; automatically including a script cannot know what
progress means in your game. Load the SDK at runtime so Vite does not try to
bundle the server-provided file:

```js
const sdkUrl = new URL('/_infuser/sdk/v1.js', location.origin).href;
const infuser = await import(/* @vite-ignore */ sdkUrl);
const session = await infuser.ready;
let save = await infuser.saves.load('progress');
const progress = save.data ?? { level: 1, stars: 0 };

// At a checkpoint, after changing progress:
save = { ...save, ...(await infuser.saves.save('progress', progress, save.version)) };
```

`session.guest` and `session.name` can label a guest run. The SDK handles which
save namespace to use. Keep its version value; a `409` means another tab or device
changed the save. Reload and resolve the game's data deliberately, rather than
retrying with a guessed version. Include your own save schema version in `data`.
Handle network/session errors visibly; do not say “saved” until the write succeeds.
Report pending edits with `infuser.saves.setDirty(true)` so the player can show
the right notice if someone opens a second copy. Register your autosave routine
with `infuser.onBeforeLeave()`. See [other tabs and saving before
leaving](../public-api.md#other-tabs-and-saving-before-leaving).

For co-op using the built-in WebRTC adapter, Play calls `infuser.peers.create()` to host a fresh joinable room.
Offer Play Solo as an unchecked checkbox if the game supports it. Join Friend uses
`infuser.peers.join({sessionId, playerId})` with the selected target. See [peer hosting](../peer-hosting.md).

For standalone play, use [optional platform detection](../peerjs.md#keep-one-project-working-in-both-places)
to select the existing local save/networking path when Infuser is absent. A failed
hosted cloud write must never silently switch to local saves.

## Keep 3D rendering fast on 4K and HiDPI displays

Infuser opens web games in a full-viewport player (`100dvh`). On 4K and Retina
displays, an uncapped `renderer.setPixelRatio(window.devicePixelRatio)` with
`renderer.setSize(window.innerWidth, window.innerHeight)` allocates an
`8.3`-megapixel (`3840 × 2160`) WebGL framebuffer, cutting fragment-bound 3D
performance to ~15 fps.

1. Request the discrete GPU with `new THREE.WebGLRenderer({ powerPreference: 'high-performance', ... })`.
2. Cap the effective pixel ratio against a 1080p (`1920 × 1080` = `2,073,600` pixel)
   budget whenever sizing the renderer, while keeping CSS at `100%`:

```js
const maxPixels = 1920 * 1080;
function resizeRenderer(renderer, camera) {
  const width = Math.max(1, window.innerWidth);
  const height = Math.max(1, window.innerHeight);
  const ratio = Math.min(window.devicePixelRatio || 1, Math.sqrt(maxPixels / (width * height)));
  renderer.setPixelRatio(ratio);
  renderer.setSize(width, height, true);
  camera.aspect = width / height;
  camera.updateProjectionMatrix();
}
```

3. Style the `<canvas>` with `display: block` and `html, body { margin: 0; overflow: hidden }`
   so inline baseline gaps cannot trigger a per-frame `ResizeObserver` / `setSize()` feedback loop.
4. Never call `infuser.saves.save`, `infuser.cloud.commit`, or `infuser.presence.get`
   inside `requestAnimationFrame` or unthrottled tick handlers.
5. Once your game manages its own 3D pixel budget (or is a lightweight 2D game that
   benefits from crisp 4K HTML/canvas rendering), set `"resolution": "native"` in
   `infuser.game.json` so the player opens at native display resolution by default
   (the player bar shows **MAX**; players can switch it to **HD** when the display
   is above the 1080p budget).

## Verify the experience

First follow [publication verification and handoff](../agents.md#publish-and-verify)
using the publisher API. The live checks below apply when an authorized game test
session is already available. Otherwise, report them as untested and hand off the
published game; do not ask for Google login or account access to complete them.

1. Publish normally for the owner to test. Use `--preview` only for admin tests.
2. Play from the Library, earn progress, close and reopen, and confirm it loads.
3. Choose **Play in guest mode**: progress must start empty. Earn different progress.
4. Reopen ordinary play: the owner's original progress must be unchanged.
5. Publish a visible change. Existing tabs retain the previous build; a fresh Play
   receives the new one. Inspect missing assets rather than hiding them with SPA fallback.
6. Remove agreed disposable test games when finished; keep the actual game published.

For multiplayer, declare the real mode and transport in `infuser.game.json` and
check capabilities first. Do not label an online game solo to get it published.
Use [WebRTC peers](../peer-hosting.md) or the [PeerJS adapter](../peerjs.md) for
compatible peer-hosted games. For a Node/WebSocket backend, use the
[managed Node recipe](node-server.md) when the installation advertises it.
Other server runtimes still use [staged images](../public-api.md).
