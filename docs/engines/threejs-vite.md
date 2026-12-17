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

[Choose your SDK](../sdk/README.md#choose-the-target) first. If using
target 1, [connect your game](../sdk/getting-started.md#connect-a-web-game)
and [test the Vite output](../sdk/testing.md) before publishing.

Use the project's existing package manager. For example, with npm and
a target 1 project, build, check and publish the same files from `dist`.
Keep the publishing step until the [checklist](../agents.md#publish-and-verify)
is complete.

```sh
npm ci
npm run build
infuser sdk check . --offline
infuser sdk check . --credentials .local/APP.credentials.json
infuser publish .local/APP.credentials.json . --web-dir dist
```

With no `--web-dir` or `web_dir` setting, `publish` detects Vite, runs
`npm run build` and uploads only `dist`. The check reads the existing export.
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

The [startup example](../sdk/getting-started.md#connect-a-web-game)
shows the Vite runtime import, readiness, first save load and recovery.
For target 1, use that example's `marked` flag and call
`void sdk.lifecycle.mark('interactive')` when the first title screen or
recovery controls accept input. Keep that call out of the save function.

```js
// At a later checkpoint, use the version from the last confirmed load or write.
async function saveProgress(progress, version) {
  const result = await sdk.saves.save('progress', progress, version);
  return result.version;
}
```

Keep edits pending while the caller awaits `saveProgress`. Update the
stored version only on success. `player.guest` and `player.name` can label
a guest run. The SDK selects the save namespace. A `409` means another tab
or device changed the save. Reload and resolve the conflict before retrying.
Include your own schema version in `progress`.
Handle network/session errors visibly; do not say “saved” until the write succeeds.
Report pending edits with `sdk.saves.setDirty(true)` so the player can show
the right notice if someone opens a second copy. Register your autosave routine
with `sdk.onBeforeLeave()`. See [other tabs and saving before
leaving](../public-api.md#other-tabs-and-saving-before-leaving).

For co-op using the built-in WebRTC adapter, Play calls `sdk.peers.create()` to host a fresh joinable room.
Offer Play Solo as an unchecked checkbox if the game supports it. Join Friend uses
`sdk.peers.join({sessionId, playerId})` with the selected target. See [peer hosting](../peer-hosting.md).

For standalone play, use [optional platform detection](../peerjs.md#keep-one-project-working-in-both-places)
to select the existing local save/networking path when Infuser is absent. A failed
hosted cloud write must never silently switch to local saves.

## Keep 3D rendering fast on 4K and HiDPI displays

Infuser opens web games in a full-viewport player (`100dvh`). On 4K and Retina
displays, an uncapped `renderer.setPixelRatio(window.devicePixelRatio)` with
`renderer.setSize(window.innerWidth, window.innerHeight)` allocates an
`8.3`-megapixel (`3840 × 2160`) WebGL framebuffer, four times as many pixels
as 1080p. The actual frame-rate cost depends on the scene and GPU.

1. Choose GPU preference in the game; request `high-performance` only if appropriate.
2. Size the drawing buffer within a starting 1080p pixel budget while keeping
   CSS at `100%`. Run this at startup and when the canvas container or display
   scale changes:

```js
const maxPixels = 1920 * 1080;
function resizeRenderer(renderer, camera) {
  const { width, height } = renderer.domElement.getBoundingClientRect();
  if (width <= 0 || height <= 0) return;
  const ratio = Math.min(window.devicePixelRatio || 1, Math.sqrt(maxPixels / (width * height)));
  renderer.setPixelRatio(ratio);
  renderer.setSize(width, height, false);
  camera.aspect = width / height;
  camera.updateProjectionMatrix();
}
```

3. Style the canvas with `display: block; width: 100%; height: 100%` in a sized
   container. Use its CSS rectangle, not framebuffer dimensions, for input.
4. Never call `sdk.saves.save`, `sdk.cloud.commit`, or `sdk.presence.get`
   inside `requestAnimationFrame` or unthrottled tick handlers.
5. Once verified on large/HiDPI displays, declare `"resolution": "game_managed"`
   in `infuser.game.json`. Infuser won't cap the iframe or offer HD/MAX.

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
