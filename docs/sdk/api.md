# SDK 1.0 game API

[Feature guide](README.md) · [Requirements](requirements.md) · [Working examples](getting-started.md) · [Verification](testing.md)

The examples use `sdk` for the browser module imported from
`/_infuser/sdk/v1.js`. Its `Infuser` object exposes the same services.
For Godot, see the [GDScript calls, return values and examples](godot.md).

## Launch

- `await sdk.ready` returns this launch's context including `app_id`,
  `build_id`, `player_id`, `name`, `avatar`, `guest`, `manifest` and `capabilities`.
  Treat IDs as opaque. The SDK handles session renewal. Never ship publishing
  credentials. Guest launches get separate temporary saves.
- Each context request times out after **10 seconds** on both preview v1
  and target 1. If `ready` rejects on timeout or another transient failure,
  offer Retry and call `await sdk.retryReady()` when the player chooses it.
  Concurrent retries share one request. The original rejected
  promise stays rejected. After success, retries return the same launch.
  A denied or expired launch needs a return to the Library. See
  [session errors and heartbeats](../public-api.md#game-sdk-and-saves).
- `sdk.version` reports `major`, `apiMajor` and `status`. Wait for `ready`
  before checking `status`. It starts as
  `"preview"` for everyone and changes to `"stable"` only for target 1.
  Use `context.manifest.sdk.target` for the behavior target and
  `sdk.supports(name)` for services available **on this launch**. Host
  acceptance of a declaration does not guarantee a guest can use it.
- `sdk.leave()` ends a launch deliberately. A hidden tab or a level change
  can resume, so keep the session alive. Use `sdk.lifecycle` for requests
  from the player.

See [Moonhop's startup and recovery screen](../../examples/moonhop/web/game.js#L55-L84).

## Profile pictures

After `ready`, check `avatars.v1`. The browser context, presence players,
session rosters and peer snapshots have an `avatar` preset ID or `null`
for initials and guests. Older hosts may omit the field. Use the same
function for your own context and the public display fields your server
sends for a rival. Keep the player's visible name next to the badge.

```js
function showPortrait(badge, player) {
  const {name, player_id, avatar} = player;
  const fallback = sdk.avatars?.fallback(name, player_id);
  badge.textContent = fallback?.initials ?? Array.from(name)[0];
  if (fallback) badge.style.backgroundColor = fallback.background;
  const url = sdk.supports('avatars.v1') && sdk.avatars.url(avatar, 128);
  if (!url) return;
  const image = new Image(48, 48);
  image.alt = '';
  image.onload = () => badge.replaceChildren(image);
  image.src = url; // Keep initials if the image fails.
}
showPortrait(document.querySelector('#me'), await sdk.ready);
```

- `avatars.url(id, size = 128)` returns the same-origin path
  `/_infuser/assets/avatars/{id}/{size}.webp` for a preset key. Only 128×128
  and 256×256 WebP images are served. Missing or malformed IDs and invalid
  sizes yield `null` from the helper. Unknown presets return HTTP 404.
  Decode with `await image.decode()` before using the image as a texture.
  No Library login, external fetch or cross-origin permission is needed.
- `avatars.fallback(name, player_id)` returns `{initials, background}` for
  white text. Numbered guests use G1, G2 and so on. Otherwise use the first code point of the first and last words, or
  the first two of a single word, then uppercase in the local locale.
  Sum the code points of the player ID (name if absent) modulo six to index
  `#244d49`, `#44405e`, `#5a4933`, `#28465d`, `#573c52`, `#40533a`.
- For managed games, use [signed seat identity](../dedicated-sessions.md)
  for the opponent. A picture may stay the same until reconnect. Names and
  portraits are display data. Authorize actions using the verified seat.
  [Sun Vault server](../../examples/sun-vault/src/main.rs) and
  [client](../../examples/sun-vault/web/game.js) show a complete table.
  The native Infuser Play pipe does not advertise this browser service.

## Progress

| Choose | Read | Write |
| --- | --- | --- |
| One JSON value per slot, `saves.v1` | `sdk.saves.load(slot)` returns `{version, data}`. A new slot has version 0 and null data. | `sdk.saves.save(slot, data, version)` returns the new version. On 409, load the competing state and resolve before writing. |
| Related files, history or binary data, `cloud_checkpoints.v1` | `sdk.cloud.load(group)`, `read` and `history` use declared groups. | `sdk.cloud.commit` writes the entire group. Keep the same payload and commit ID after a lost reply. Use `resolve` for conflicts. |

[Moonhop reads the slot before retrying](../../examples/moonhop/README.md#what-if-the-save-reply-disappears).
Its single number can only increase, so the game can keep the higher
unlock after a conflict. Choose a policy that fits your game.

Use the [slot example](../engines/threejs-vite.md#add-cloud-saves-to-the-actual-gameplay-loop)
or [checkpoint workflow](../cloud-save-design.md#browser-workflow), including
[`encodeBinary` and `decodeBinary`](../cloud-save-design.md#binary-files).
Do not overwrite unknown schemas. On `conflict_already_resolved`, reload the
current checkpoint instead of submitting the stale choice again. A slot
write has no commit ID. Read it back before deciding how to retry.

`sdk.saves.setDirty(true)` reports unsaved edits. Clear it after confirmation.
`sdk.tabs.others` counts other tabs. `sdk.onBeforeLeave(callback)` returns an
unsubscribe function. [These signals](../public-api.md#other-tabs-and-saving-before-leaving)
cannot guarantee a final write. Save at progress boundaries.

## Preferences

`await sdk.environment.prepare()` reads per-game settings. Apply `muted`,
`gain` (0–1) and `textScale` (0.5–3) to your own mixer and UI. If mute is
unknown, remain silent until the player chooses. Change settings with
`await sdk.environment.configure({muted, gain, textScale})` and check
`persisted` before promising they will survive a reload. These preferences
follow this profile across builds on the same browser and use none of the
game's device setting quota.

`sdk.environment.current()` returns the current settings, viewport `rect`,
`visible`, `focused`, `suspended`, `locale`, `reducedMotion` and `highContrast`.
`sdk.environment.subscribe(fn)` returns an unsubscribe function. In Godot
use `prepare_environment()` and `configure_environment(muted, gain, scale)`.

For other device-local choices, [`sdk.device`](../public-api.md#device-settings)
offers `get`, `set`, `remove`, `all` and `persisted`. Allow defaults if
`device_settings.v1` is unavailable. Store progress in saves.

In Moonhop, [prepare and subscribe](../../examples/moonhop/web/game.js#L60-L64)
before [playing a note](../../examples/moonhop/web/game.js#L22-L32).
The [mute button](../../examples/moonhop/web/game.js#L86-L90) changes the
same settings the mixer uses.

## Controls

[Draw “Press X to jump”](button-prompts.md) · [Inspect the playable game's input loop](../../examples/moonhop/web/controls.js#L36-L54)

`sdk.input.createTracker({onReset})` returns a tracker. Clear the game's held
actions in `onReset`. In your existing loop, `tracker.sample(pad, seat)`
returns newly pressed button indices. `tracker.device(seat)` returns the last
deliberate input type or null. Call `tracker.dispose()` on teardown.

Register an action with `sdk.input.bind('jump', resolveBinding)`. The resolver
receives `{device, seat}` and returns the current `{pad, index, label}` or a
keyboard or mouse `{label}`. The return value of `bind` removes the binding.
Use `sdk.input.prompt('jump', {device, seat})` after a remap or device change.
If there is a prompt, draw `glyph` with `accessibleLabel` or use `text` when
no image is available. An unbound action returns `null`.

`glyph` is a transparent SVG data URL with a 64 × 64 viewBox, or `null`.
`await sdk.input.rasterize(prompt, size)` returns a square PNG data URL
(default 64 pixels, integer 16–512) or `null` for an invalid size or missing
glyph. See [image examples and fallbacks](button-prompts.md#image-formats-and-transparency).
Godot's [`Infuser.action_label(action, joypad)`](button-prompts.md#godot-web) returns text.

The game decides when to show prompts. See [controls](../game-controls.md)
for `sdk.gamepads.layout` and `faceButton`, non-standard pads and complete
menu navigation.

## Lifecycle

### Startup health reporting

Infuser can tell when it opens your game, but only your game knows when
the player can act. [Automated playtests](testing.md#exercise-startup-locally)
wait for this signal so they can catch startup failures before an update
ships. After release, operators can see how many launches of each build
reached a usable screen. A sudden drop can flag a problem, though a player
who closes the game early can also leave a launch unmarked.

After `ready` resolves, call `void sdk.lifecycle.mark('interactive')` once
per launch, as soon as the [first usable screen](requirements.md#during-play)
accepts input. Don't wait for the player's first click or for the report
to succeed.

For example, [Moonhop](../../examples/moonhop/web/game.js#L55-L84) waits
while “Checking progress…” is on screen. It sends the signal when the
player can jump or, if the save service is down, when they can press
**Retry**. Both screens let the player act. To report the start of a
round separately, use the optional `gameplay` mark.

### Requests from the player

Register `sdk.lifecycle.onRequest(kind, handler)` before accepting input.
The player may request `pause` and `resume` on visibility changes, `save_now`
near a visit cutoff, or `save_now` followed by `closing` before exit or reload.
Handlers receive `{reason, remaining, signal}` with milliseconds remaining
and an abort signal. Return `completed`, `declined`, `unsupported` or `failed`.
Decline a pause if the player already paused. A resume may follow a lost
pause reply. Resume only a pause owned by Infuser.
See [Moonhop's pause and resume handlers](../../examples/moonhop/web/game.js#L111-L125)
and [how it tracks a manual pause](../../examples/moonhop/web/game.js#L93-L95).

```js
const off = sdk.lifecycle.onRequest('save_now', async ({signal}) => {
  if (!canSaveSafely()) return 'declined';
  const result = await commitCurrentCheckpoint(signal);
  return result.status === 'saved' ? 'completed' : 'failed';
});
```

The game supplies both functions. Honor the deadline. Call `off()` to
unregister. A crash or revoked launch may give no warning.

## Records

Private records are optional. Declare them under `sdk.features` in
`infuser.game.json`. Here is a complete `sdk` object for a game that earns a
badge and tracks a high score.

```json
{
  "target": 1,
  "features": {
    "achievements.v1": {
      "items": [{"id": "first_lantern", "name": "First light"}]
    },
    "bests.v1": {
      "items": [{"id": "lanterns", "label": "Lanterns", "unit": "count", "order": "max", "rules": 1}]
    }
  }
}
```

Choose permanent IDs before promotion.
The server accepts static WebP icons up to 512 × 512 and 64 KiB each. Retained
icons count against the installation budget with a further 8 MiB limit per game.
A changed unit, order or rules version needs a new best ID.
Keep an active achievement ID for spelling, artwork or description changes
only when the achievement still means the same thing. Removing an ID from a
live release retires it. A new build cannot reuse it, even after pruning.
Rolling back to a previously live build restores its original IDs.

When a dedicated server resolves the round, it can
[credit the player directly](../dedicated-sessions.md#credit-a-player-after-a-disconnect)
even if their browser has disconnected.

Save progress first. Check `sdk.supports('achievements.v1')` and
`sdk.supports('bests.v1')` independently. For example, after a confirmed
save, call `void sdk.achievements.reportEarned(['first_lantern'])` or
`void sdk.bests.report('lanterns', count)`.

| Browser call | Result when available |
| --- | --- |
| `sdk.achievements.reportEarned(ids, {source})` | `{status:"recorded", added:[...]}`. Only newly earned IDs appear during play. An empty batch returns `skipped`. |
| `sdk.achievements.list()` | `{status:"ok", ids:[...]}` for this player. |
| `sdk.bests.get(id)` | With `bests.read.v1`, `{status:"ok", value}` for this player's declared metric. A null value means no record yet. Zero is a valid score. |
| `sdk.bests.report(id, value, {source})` | `{status:"recorded", value}` with the retained minimum or maximum. Use integer units between −2,147,483,647 and 2,147,483,647. |

To show a record before the first lap, check the launch capability and
read the declared metric without writing a placeholder score.

```js
if (sdk.supports('bests.read.v1')) {
  const result = await sdk.bests.get('lap_ms');
  if (result.status === 'ok' && result.value !== null)
    showBestTime(result.value);
}
```

Older hosts can support reporting alone. Keep the game playable if the
read is unavailable. The HTTP read is `GET /_infuser/api/v1/bests/v1/{metric}`.

Use `source: "play"` for a new event and `source: "restore"` when resubmitting
saved facts. Restore is quiet. See [Moonhop's saved crossing](../../examples/moonhop/web/progress.js#L30-L35)
and [quiet restore](../../examples/moonhop/web/progress.js#L15-L18). The optional helpers return `unavailable`
when the provider is absent, `rejected` for invalid or denied operations,
and `retryable` for uncertain results. Never erase progress because a read
is unavailable. Batch restored awards in groups of up to
128. Keep each request within 8 KiB and below 120 calls per launch per minute.
An interrupted request can have committed. Resubmit the same facts on the
next normal load. Guests can play without either store. A beta uses private
records that expire on replacement, discard or promotion.

## Other integrations

These services have their own manifest and host requirements. Preserve
existing multiplayer integrations when [choosing a target](README.md#choose-the-target).

| Task | SDK methods and guide |
| --- | --- |
| See who's playing or join a friend | [`presence.get`, `presence.setActivity`](../presence.md) and [`launchIntent.consume`](../launch-intents.md) |
| Host or join a room | [`peers.create`, `peers.join`](../peer-hosting.md) or [`peerjs.create`, `peerjs.join`](../peerjs.md) |
| Start and stop a backend | [`runtime.acquire`, `runtime.status`, `runtime.release`](../runtime-sessions.md) |
| Recover a dedicated match after reopening the game | [`sessions.resumable`, `sessions.connect({action:'recover', claim})`](../dedicated-sessions.md#resume-from-a-new-browser-or-device) |
| Connect to a dedicated game | [`sessions.connect`, `sessions.disconnect`](../dedicated-sessions.md) |
