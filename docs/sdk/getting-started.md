# First integration

[Choose the target](README.md#choose-the-target) before editing. If your
game already uses Infuser, [upgrade in place](../sdk-upgrades.md). Keep
the game's existing ID and save format.

## Read a complete game

[Moonhop](../../examples/moonhop/README.md) is a playable Web game with
[controller prompts](button-prompts.md), pause, audio, guest play and a
versioned JSON save. Follow a crossing from first input through a lost
save reply, or generate a smaller starter with file checkpoints below.

## Try a working game

Use a [publisher](../publisher-install.md) with `sdk init`. Pick **one**
starter below in an empty directory. These steps stay local. In a
nonempty project, `sdk init` only proposes a change.

**Web** · Plain HTML and JavaScript, ready to run in the local check.

```sh
infuser sdk init lantern --engine web --target 1
infuser sdk check lantern --offline
```

**Godot Web** · Use Godot 4.6.3 with matching export templates. The starter
sets up the autoload, JavaScript bridge and Web export preset.

```sh
infuser sdk init lantern --engine godot --target 1
godot --headless --path lantern --export-release Web "$PWD/lantern/export/index.html"
infuser sdk check lantern --offline
```

[Playtest the export](testing.md) to check Lantern Sprint startup and recovery. Follow one
button press through [Web](../../sdk/starter/game.js) or
[Godot](../../sdk/starter/main.gd). Both save a checkpoint before reporting
an achievement and a personal best. Replace the sample title, IDs and rules
before your game's first publish. You can omit both optional services.

## Connect a Web game

Merge the following fragment into `infuser.game.json` for a game using
JSON save slots. Keep the rest of your manifest. For a game without saved
progress, omit `saves.v1`. For declared file groups, use
[`cloud_checkpoints.v1`](../cloud-save-design.md) instead.

```json
{
  "play_modes": ["solo"],
  "solo_runtime": "client_only",
  "sdk": {"target": 1, "required_capabilities": ["identity.v1", "saves.v1"]}
}
```

Infuser supplies the SDK on hosted launches. Load the exact same URL
once at runtime. Keep it out of the bundle. If the game also runs
[standalone](../peerjs.md#keep-one-project-working-in-both-places), choose
the hosted path before importing. A failed hosted request must stay visible.

This example connects an existing game's UI. The game supplies the mixer,
schema validator and screen functions. Each screen installs usable controls
before returning. The first usable screen may be a Retry button.

```js
const url = new URL('/_infuser/sdk/v1.js', location.origin).href;
const sdk = await import(/* @vite-ignore */ url);
let marked = false;
async function start(context = sdk.ready) {
  disablePlayAndSaving();
  let player;
  try {
    player = await context;
    applySettings(await sdk.environment.prepare());
    const slot = await sdk.saves.load('progress');
    const progress = slot.version === 0 ? newGame() : validateSave(slot.data);
    showTitle(player, progress, slot.version);
  } catch (error) {
    showRecovery(error, () => start(sdk.retryReady()));
  }
  if (player && !marked && sdk.supports?.('lifecycle.v1')) {
    marked = true;
    void sdk.lifecycle.mark('interactive');
  }
}
await start();
```

Only enable saving after a successful, understood load. On a denied or
expired launch, offer a return to the Library. See [startup and saving](api.md)
for errors, retries and conflict handling. For a complete checkpoint example
see the [starter's save code](../../sdk/starter/checkpoint.js).

## Connect Godot Web

Follow the [Godot export recipe](../engines/godot-web.md) for the autoload
and preset. In GDScript, await `Infuser.call_api("ready")` and check
`result.ok`. A new call can retry a transient startup failure.
Use `await Infuser.prepare_environment()` before audio. Call
`Infuser.mark("interactive")` when the player can act. Keep calls out of
per-frame processing. The starter shows the matching save and recovery UI.

In the Godot starter, follow [preferences and loading](../../sdk/starter/main.gd#L30-L37),
[conflict handling](../../sdk/starter/main.gd#L38-L54), then [focus, the interactive
mark and private records](../../sdk/starter/main.gd#L55-L67). For controls,
see [showing a Jump label from Input Map](button-prompts.md#godot-web). Keep the same stable IDs between game
code and [record definitions](api.md#records).

## Finish

Check the [player requirements](requirements.md), [test the built export](testing.md)
and return to the [publishing checklist](../agents.md#explicit-play-modes).
