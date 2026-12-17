# Infuser SDK 1.0

A game chooses a behavior target at publish time. Target 1 selects SDK
major 1 and wire API major 1. Manifest schema 1 and the host build version
are independent. Installing an Infuser update does not change a game's
target. Older games keep working without a rebuild. See [starters](sdk-starters.md)
and [upgrade instructions](sdk-upgrades.md).

## Support

| Integration | What authors can rely on |
| --- | --- |
| Web target 1 | Versioned browser entry point, launch identity and guest isolation, saves, checkpoints, device settings, lifecycle requests, input and environment helpers. Private awards and bests require declarations and an available provider. |
| Godot Web | Single-player Web export tested with Godot 4.6.3 and matching templates. Use those for the tested path. Version 4.7.2 is documented for the multiplayer preview and remains unverified for target 1. |
| Infuser Play | Keep all exports of a desktop game on the existing SDK. Linux pipe v1 is experimental and only tested through the acceptance runner. Installed Flatpak and Windows validation are outstanding. |
| Other adapters | Unity, Rust/wasm, Node, PeerJS and multiplayer-specific bindings keep their existing support levels. No new platform certification. |
| Existing games | No declaration selects the legacy entry point. A pair of explicit majors without a target keeps preview v1. Both keep launching. The upload policy below applies to new builds. |

The scope of mandatory upgrades is client-only single-player Web, including
Godot Web. Infuser checks the submitted manifest and complete export. A
validated native bundle, multiplayer or shared-server declaration, or a
non-Godot WebAssembly export (Wasm without a Godot pack) stays on its
existing integration. The editable engine label does not grant an exemption.

Check `GET /api/publisher/capabilities`. Every host accepting target 1 advertises
`sdk_contract.status: "stable"` and the supported target/major pairs. Policy
controls `recommended_target` and `required_target` independently of stability.
The older publisher field `sdk.status` remains `preview`. After `ready`, JavaScript
`version.status` and the launch's `capabilities.sdk.status` are `stable` for
target 1 and `preview` for untargeted v1. Use the launch manifest's
`sdk.target` to identify the game's behavior. Check capabilities separately
before calling optional services. An old host missing the contract cannot
retain target 1. When the active game already has a target, the publisher
checks `sdk_contract.active_target` and stops before upload if the project
loses or lowers that target. The server also checks at activation, including
queued updates. For an intentional rollback see [HTTP publishing](publishing-http.md#sdk-rollback).

For a new Three.js/Vite integration, put this in `infuser.game.json`:

```json
{
  "sdk": {
    "target": 1,
    "required_capabilities": ["identity.v1", "saves.v1"]
  }
}
```

Import at runtime. Infuser adds the selected SDK module when it serves the
hosted page, so a local build does not need the script tag:

```js
const url = new URL('/_infuser/sdk/v1.js', location.origin).href;
const infuser = await import(/* @vite-ignore */ url);
const session = await infuser.ready;
console.log(infuser.version); // {major: 1, apiMajor: 1, status: 'stable'}
```

If `ready` rejects during a temporary outage, offer Retry and call
`await infuser.retryReady()` on that action. Concurrent callers share one
attempt. After a successful start the same context is returned. A rejected
promise already saved in a local variable stays rejected. Use the return
value of `retryReady()` or read `infuser.ready` again. A denied or expired
launch needs a return to the Library. Never treat a failed launch as an
empty save. Godot Web retries transient failures on the next
`Infuser.call_api("ready")`.

Infuser does not rewrite a game's bundled JavaScript or its exported
`index.html`. When opting an existing project into major 1, update its runtime
import and remove any legacy SDK tag. A module tag may stay only when its URL
matches the SDK path selected by the manifest. Do not load the legacy file and v1, or the same
file under two URLs, in one page. That second copy is unsupported. Builds with
no `sdk` declaration are served `/_infuser/sdk.js`.

## Required and optional features

`GET /api/publisher/capabilities` includes:

```json
{
  "sdk": {
    "status": "preview",
    "majors": [1],
    "api_majors": [1],
    "default_major": 1,
    "path": "/_infuser/sdk/v1.js",
    "api_base": "/_infuser/api/v1",
    "capabilities": ["identity.v1", "saves.v1", "device_settings.v1",
                     "cloud_checkpoints.v1", "runtime_sessions.v1", "presence.v1",
                     "launch_intents.v1", "sessions.v1", "connections.websocket.v1"],
    "legacy_path": "/_infuser/sdk.js"
  }
}
```

For a peer-hosted game with independent rooms, require `peers.rooms.v1` plus
the adapter capability (`peers.webrtc.v1` for the built-in transport or
`peers.peerjs.v1` for PeerJS). All require TURN. Peer-hosted WebRTC rooms admit
2–8 players, including the host. `multiplayer.max_players` chooses the cap
inside that range. A full room reports reason `full`, and a leave frees the
seat. PeerJS also requires the private PeerServer service. Older servers may
advertise WebRTC without independent rooms.
`device_settings.v1` is optional. It stores a few kilobytes of JSON preferences
in the browser on the Library origin, keyed by game and player, so they survive
a new build. `capabilities.device_settings` advertises `{version, max_bytes,
max_keys, max_key_length}` (version 1: 8192 bytes, 32 keys, 64-character names).
See [Device settings](public-api.md#device-settings). Do not require it for a
game that can fall back to defaults.

The same SDK advertisement appears in `session.capabilities.sdk`. Capabilities describe API
availability; the game's existing topology, save-group and launch-intent
manifest declarations still determine which features it can use.

Declare only capabilities without which the game cannot work. For optional
features, inspect capabilities and keep the game playable if absent. A missing
optional feature is not a publish/launch error. Unknown required capability,
unsupported SDK major or unsupported API major is rejected with HTTP 422 before
accepting a build, and checked again at promotion and launch. Example:

```json
{"error":"required capability unavailable: peers.webrtc.v1"}
```

There is no automatic major substitution. Unsupported versioned routes return
404 rather than serving a newer SDK or the game's SPA shell. No code executes on
the server to detect features: agents declare what their game needs.

## Wire routing

The v1 SDK uses `/_infuser/api/v1` followed by the existing feature route:
`/context`, `/heartbeat`, `/saves/SLOT`, `/cloud/v1/groups/GROUP`, `/runtime/v1`,
`/presence/v1`, `/launch-intent/v1/consume`, `/connections/v1/...`, and `/peers/...`. Feature-specific
`v1` components remain explicit; they are independent of SDK packaging.
Authentication, origins, save ownership, guest isolation, readiness and error
semantics are unchanged. Context, declared checkpoints, runtime sessions,
presence and launch intents retain their existing response shapes.

## Target 1 publishing

Use the [starter](sdk-starters.md) for a working declaration. Put optional
records under `sdk.features`. The [Lantern example](../tests/fixtures/sdk-target-1/lantern-sdk.json)
is a complete `sdk` object with one achievement and one best. Choose permanent
IDs before promotion. The publisher
checks host support and compares the stored declaration digest before promotion.
The server accepts static WebP icons up to 512 × 512 and 64 KiB each. Retained
icons count against the installation budget with a further 8 MiB limit per game.
A changed unit, order or rules version needs a new best ID.
Keep an active achievement ID for spelling, artwork or description changes
only when the achievement still means the same thing. Removing an ID from a
live release retires it. A new build cannot reuse it, even after pruning.
Rolling back to a previously live build restores its original IDs.

Await `Infuser.ready` first. Call `Infuser.lifecycle.mark('interactive')` when
input is usable. Report records after updating the game's own save. Optional
services never gate progress. Check `Infuser.supports('achievements.v1')` or
`Infuser.supports('bests.v1')` for the current launch.

| Browser call | Result when available |
| --- | --- |
| `Infuser.achievements.reportEarned(ids, {source})` | `{status:"recorded", added:[...]}`. Only newly earned IDs appear during play. An empty batch returns `skipped`. |
| `Infuser.achievements.list()` | `{status:"ok", ids:[...]}` for this player. |
| `Infuser.bests.report(id, value, {source})` | `{status:"recorded", value}` with the retained minimum or maximum. Use integer units between −2,147,483,647 and 2,147,483,647. |

Use `source: "play"` for a new event and `source: "restore"` when resubmitting
saved facts. Restore is quiet. The optional helpers return `unavailable`
when the provider is absent, `rejected` for invalid or denied operations,
and `retryable` for uncertain results. Never erase progress because a read
is unavailable. Batch restored awards in groups of up to
128. Keep each request within 8 KiB and below 120 calls per launch per minute.
An interrupted request can have committed. Resubmit the same facts on the
next normal load. Guests can play without either store. A beta uses private
records that expire on replacement, discard or promotion.

### Release and rollback

Merging triggers the normal release workflow. The default binary includes
the target 1 reader and providers. Existing configurations start in reader-only
mode. No target 1 build can be submitted or promoted until an operator opts in.

The following are defaults in the existing `[controller]` section of
`/etc/infuser/infuser.toml`. Changes take effect after checking the
configuration and restarting `infuser.service` during a quiet period.
Use the updated controller to check these fields.

```toml
[controller]
sdk_target_1 = "off"
sdk_records = false
```

1. Before the first upload, verify a backup and restore into disposable
   storage. Keep a release with target 1 readers for recovery. Check authorized
   game copies on a test installation before changing production.
2. Set `sdk_target_1 = "accept"` to permit target 1 submissions and promotions
   without recommending the target or showing Library upgrade prompts.
   This applies to **every publisher on that host**. Test with a disposable
   game. Set `sdk_records = true` independently to enable private achievements
   and bests for eligible players. Check save restoration with both settings.
3. Set `sdk_target_1 = "recommend"` when ready to offer the Web target to new
   games and show eligible owners their upgrade prompts. Existing builds
   retain their SDK. In Operator tools → Host health, SDK game starts shows
   cumulative launches and first interactive marks per retained target 1
   build, excluding private betas. Compare changes in both counters around
   an update. An unmarked launch can also mean an early exit or a game that
   never calls `mark`. These counts cannot replace private catalog replay.
4. Set `sdk_target_1 = "require"` to advertise `sdk_contract.required_target: 1`
   alongside the recommendation. Every supported build needs target 1 to
   publish, including updates and private betas. Owners see the requirement
   on older games. Existing launches, metadata edits and separate held betas
   continue normally. Older queued updates wait for replacement or relaxation
   of the policy. [Explicit rollback](publishing-http.md#sdk-rollback) can
   still restore a retained build.

Return to `"recommend"` to make upgrades optional again.
To stop recommendations return to `"accept"`. To pause publication select
`"off"`. Existing games can still launch. Set `sdk_records = false` to
return `unavailable` without deleting records. None of these changes needs
a new binary.

**Even an unpromoted target 1 upload requires compatible readers.** A code
revert to a pre-target binary cannot read that database. Keep the reader
and disable the affected service instead. Returning to an incompatible
binary requires restoring matching configuration and a pre-target backup,
losing later writes. Older strict configurations reject the new keys too.

### Replaying the compatibility tests

- Run `bash tests/sdk_changeover.sh` with Node 24. It publishes a JavaScript
  fixture once, restarts the local server with both service configurations,
  checks the served file digest and restores a medal from the original save.
  It exercises a SQLite backup with reordered declaration keys and verifies
  that incompatible catalog writes fail. Each phase starts a new process
  using the same binary with different runtime settings. Test earlier
  release binaries separately before relying on a binary rollback.
- Run `python tests/godot_pipe_probe.py` on Linux with Godot 4.6.3 and its
  release templates. Stock Godot could read inherited stdin, but opening a
  separate inherited output descriptor as a file failed. The probe passes
  random names on stdin for two owner-only FIFOs, unlinks both on handshake,
  and exchanges length-prefixed frames independently of logs. It tests a
  1 MiB checkpoint, reversed replies, shutdown and oversized input. This is
  a transport experiment with a test parent.
- Run [the Linux export pair](developer-testing.md#native-godot) for actual
  Play and browser calls, including a checkpoint round trip, award, best and guest.

### Linux Play binding

The Linux `pipe: 1` advertisement means the host understands the protocol.
Its status is `preview`. Keep production games on preview v1 across **all**
exports until the installed Flatpak is verified. For a disposable client-only
Godot project, copy the whole current
`addons/infuser` folder, set `sdk.target` to 1 and re-export Linux x86-64
and Web. Keep project setting overrides enabled. Use the [usual export
settings](engines/godot-native.md#publish-web-and-infuser-play-together)
with only `native_linux` and `web_dir`. The publisher checks the host's
`sdk_contract.native` entry and marks the Linux archive with `sdk_pipe: 1`.
A previous export without the new adapter cannot perform the handshake.
A preview project still omits this field and uses the v1 launch file.

Play advertises `X-Infuser-Play-Sdk: pipe.v1` independently of `visits.v1`.
An old client gets an update notice before it can consume the request.
Play passes random pipe names and a single-use challenge on stdin. It removes
the two owner-only FIFO names at handshake. The hello carries the adapter revision in `adapter` independently of protocol `version`. The adapter checks the save
namespace before sending SDK calls. Each JSON message has a four-byte
little-endian length, a 2 MiB limit and a request ID. At most four operations
are in flight. A timeout or cancellation cannot prove a write failed.
Retain the same pending checkpoint for retry.

Play owns the launch credential, HTTPS validation, heartbeat and exit.
The game receives a filtered context. Use the same Godot calls for identity,
checkpoints, presence, intent, launch marks, awards and bests as on Web.
The pipe has no gameplay transport. Save separation still depends on trusted
native software. For a visit, Play requests a save near cutoff and a graceful close in the
last few seconds. Register `Infuser.on_request(kind, handler)` in Godot. The
adapter dispatches `pause`, `resume`, `save_now` and `closing`, passes through
the reason string, and answers unknown kinds with `unsupported`. The
handler takes reason and remaining milliseconds and returns the same status
as the browser handler. A deadline or revocation takes priority over any reply.
Installed Flatpak certification remains open. Windows stays on the preview SDK pending separate validation.

The [implementation plan](sdk-1-plan.md) tracks the remaining gates. The
JavaScript replay covers game logic on a local host. It cannot certify a
playable route, a physical controller or an installed desktop client.

### Web integration

Register handlers before accepting player input. The player may request
`pause` and `resume` on visibility changes, `save_now` near a visit cutoff
and `save_now` followed by `closing` before an in-player return to the Library
or planned reload. Each handler receives `reason`, milliseconds `remaining`
and an abort `signal`. Return `completed`, `declined`, `unsupported` or `failed`.
Only return `completed` for a confirmed save. A game already paused by the
player should decline a pause request. A timed-out visibility pause may be
followed by a resume. The SDK passes it to the game only for a completed
pause. Honor the abort signal and release only pauses owned by Infuser. No request is guaranteed on tab close,
crash or revocation.

```js
const off = Infuser.lifecycle.onRequest('save_now', async ({signal}) => {
  if (!canSaveSafely()) return 'declined';
  const result = await commitCurrentCheckpoint(signal);
  return result.status === 'saved' ? 'completed' : 'failed';
});
```

The game supplies both functions and calls `off()` to unregister.
`environment.current()` reads the viewport, visibility, focus, language and
browser preferences. `environment.subscribe(fn)` returns an unsubscribe
function. Await `environment.prepare()` before the first sound. Apply the
returned mute, gain and text scale, and treat unknown mute as silent until
the player chooses. `environment.configure({muted, gain, textScale})`
stores per-game device preferences and reports `persisted`. Godot provides
`prepare_environment()` and `configure_environment(muted, gain, scale)`.
The game applies these values to its own mixer and UI.

Call `input.createTracker({onReset})` once. Clear held actions in `onReset`,
use `sample(pad, seat)` in the existing input loop for fresh button presses
and `device(seat)` for the last deliberate input. Call `dispose()` on teardown.
Use `await input.rasterize(prompt)` for a PNG or Godot's
`Infuser.action_label(action, joypad)` for an InputMap label.

Use `input.bind('jump', ({device, seat}) => resolveJump(device, seat))`.
Return the current `{pad, index, label}` or a keyboard or mouse `{label}`.
`input.prompt('jump', {device: 'gamepad', seat: 0})` resolves the current
mapping every time. Render the optional SVG image source with its
`accessibleLabel`, falling back to `text` when the image is absent. The
game decides when to show prompts.

Run the changeover script with `INFUSER_SDK_BROWSER=1` and the repository's
Playwright setup to include the Chromium player test under the server's CSP.
It generates a fresh Web starter, publishes it to the disposable server,
saves progress and confirms the next launch restores it.
