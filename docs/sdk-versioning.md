# SDK compatibility foundation — preview

Audience: game authors and their agents.

SDK major 1 and game API major 1 now have independent, explicit entry points.
**This is a 1.0 candidate, not a stable 1.0 release.** Check the installation's
advertised capabilities before using a feature. Manifest schema 1 describes the
manifest document format, independently of SDK versions.

For a new Three.js/Vite integration, put this in `infuser.game.json`:

```json
{
  "sdk": {
    "major": 1,
    "api_major": 1,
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
console.log(infuser.version); // {major: 1, apiMajor: 1, status: 'preview'}
```

Infuser does not rewrite a game's bundled JavaScript or its exported
`index.html`. When opting an existing project into major 1, update its runtime
import. An old module tag can stay: a page that already has the exact path for
this manifest is left as it is. Do not load the legacy file and v1, or the same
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

## Target 1 pilot

Use a disposable local installation with synthetic players. Standard builds
continue to publish preview games. They reject target 1. Keep production
projects at their existing level until the [release checks](sdk-1-plan.md#acceptance-and-release)
pass. Do not run a pilot binary against production state.

| Cargo features | Publishing and discovery |
| --- | --- |
| Default | Original capabilities. No target 1 advertisement. |
| `sdk-pilot` | Accept target 1 web builds, retain declarations and enable launch marks. Reports resolve as unavailable. |
| `sdk-records` | Also enable private awards and personal bests for eligible signed-in players. |

For a pilot web project use the [sample SDK declaration](sdk-1-plan.md#the-publishing-contract).
Omit the example icon unless the export contains that file. The publisher
checks host support and compares the stored declaration digest before promotion.
The server accepts static WebP icons up to 512 × 512 and 64 KiB each. Retained
icons count against the installation budget with a further 8 MiB limit per game.
A changed unit, order or rules version needs a new best ID.

Await `Infuser.ready` first. Call `Infuser.lifecycle.mark('interactive')` when
input is usable. Use the [reporting calls](sdk-1-plan.md#discovery-and-operations)
after updating the game's own save. Batch restored awards in groups of up to
128. Keep each request within 8 KiB and below 120 calls per launch per minute.
An interrupted request can have committed. Resubmit the same facts on the
next normal load. Guests can play without either store. A beta uses private
records that expire on replacement, discard or promotion.

### Reproducing the pilot

- Run `bash tests/sdk_changeover.sh` with Node 24. It publishes a JavaScript
  fixture once, restarts the local server with both service configurations,
  checks the served file digest and restores a medal from the original save.
  It exercises a SQLite backup, an older catalog write and downgrade refusal.
  Roll back to the compatible pilot binary to turn off the stores. Restore a
  pre-pilot backup to return to a pre-pilot host.
- Run `python tests/godot_pipe_probe.py` on Linux with Godot 4.6.3 and its
  release templates. Stock Godot could read inherited stdin, but opening a
  separate inherited output descriptor as a file failed. The probe passes
  random names on stdin for two owner-only FIFOs, unlinks both on handshake,
  and exchanges length-prefixed frames independently of logs. It tests a
  1 MiB checkpoint, reversed replies, shutdown and oversized input. This is
  a transport experiment with a test parent. Infuser Play still uses its
  preview protocol. Target 1 native publishing stays closed pending a real
  Play integration, including Windows, disconnect and Flatpak tests.

The [implementation plan](sdk-1-plan.md) tracks the remaining gates. The
JavaScript replay covers game logic on a local host. It cannot certify a
playable route, a physical controller or an installed desktop client.
