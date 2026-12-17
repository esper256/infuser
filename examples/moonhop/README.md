# Moonhop · an SDK 1.0 Web game

Guide a rabbit to the lantern. Jump one stone or leap two. Landing in
water sends you back to shore. Finishing a lake unlocks the next one.
The game remembers completed crossings, so you can leave between lakes.

![Moonhop after the first jump, with Xbox X for Jump and A for Leap](../../docs/sdk/images/moonhop.png)

The complete game is in [web/](web/). Start at [index.html](web/index.html)
and follow [game.js](web/game.js). There is no build step. The
[manifest](infuser.game.json) selects the export folder and target 1.
Identity and saves are essential. Earning the first-crossing badge is optional.

## Try it

From the Infuser repository root, use the [publisher](../../docs/publisher-install.md)
to run `infuser sdk sandbox examples/moonhop`. Open the printed URL and
press **Play Web**. Try the controls below or [simulate a lost reply](../../docs/sdk/sandbox.md#break-a-save-and-recover).

For a quick automated startup check, use the [local browser setup](../../docs/sdk/testing.md#exercise-startup-locally).

```sh
infuser sdk check examples/moonhop --offline --playtest
```

This automated check reaches a playable screen, then simulates a save outage.
It should reach recovery without writing. It exits without uploading anything.
Opening the HTML file directly would skip the hosted SDK and launch context.

For hosted verification, use a **separate test game** on an Infuser host that
accepts target 1 and [unpublished betas](../../docs/agents.md#optional-unpublished-beta).
[Connect that game](../../docs/agents.md#connect-once) and use its credentials
only. This command uploads a private build to that game.

```sh
infuser publish .local/MOONHOP.credentials.json examples/moonhop --beta
```

Open the beta and press Play. Try one column at a time, or click the
on-screen buttons. A newly connected controller may need a release and
fresh press before the first move.

| Action | Keyboard | Standard pad | Xbox | PlayStation | Nintendo |
| --- | --- | --- | --- | --- | --- |
| Jump or retry | X | Left | X | Square | Y |
| Leap | Z | Bottom | A | Cross | B |
| Pause or resume | P | Right | B | Circle | A |
| Toggle sound | M | Top | Y | Triangle | X |

1. Press **Jump → Leap → Leap → Jump**. Lake 2 appears after saving.
2. Return to the Library and launch again. Expect Lake 2. Try a guest
   launch where available. Expect Lake 1, then Lake 2 again as the owner.
3. Change [Jump's index](web/controls.js#L2-L7) from 2 to 0 and swap Leap
   to 2. Launch the changed build. On Xbox the tutorial should now say
   “Press A to jump” and A should actually jump one stone.

## Follow one crossing through the source

| What the player sees | Where to look | What to adapt in your game |
| --- | --- | --- |
| Checking progress | [Launch and load](web/game.js#L55-L68) · [slot validation](web/progress.js#L8-L21) | Wait for identity and a valid save. Only a new slot starts at zero. The SDK scopes the same slot name to the launch, including guests. |
| A usable first screen | [Rendering and interactive mark](web/game.js#L69-L83) | Make the controls usable first. Mark once even if the first usable action is Retry. |
| Sound, text and motion choices | [Apply preferences and play a note](web/game.js#L14-L32) · [mute toggle](web/game.js#L86-L90) · [styles](web/style.css#L37-L46) | Use the saved gain. Only play sound when mute is explicitly false. Subscribe to later changes. |
| A tutorial that matches the active device | [Bindings](web/controls.js#L1-L20) · [fresh presses](web/controls.js#L22-L54) · [draw each prompt](web/controls.js#L56-L72) | The same table drives input and artwork. See [how to draw a glyph](../../docs/sdk/button-prompts.md). No held movement survives a reset. |
| Pause, resume and Retry | [Button states](web/game.js#L48-L53) · [player actions](web/game.js#L86-L108) · [host requests](web/game.js#L111-L125) | Reuse controls on recovery screens. Remember who paused so returning to a tab cannot undo a manual pause. |
| Saving crossing | [Reach the lantern](web/game.js#L96-L105) · [write with the loaded version](web/progress.js#L23-L36) | Choose a meaningful checkpoint. Keep the unsaved result until the write is confirmed. |
| First crossing badge | [Definition](infuser.game.json#L9-L13) · [earn](web/progress.js#L30-L35) · [restore](web/progress.js#L15-L18) | Report only a saved fact. Later loads can quietly restore the badge. The game works if records are unavailable. |

## What if the save reply disappears?

Suppose you finish Lake 1. The server saves `{"schema":1,"cleared":1}`,
but the response is lost. [Moonhop shows Retry](web/game.js#L69-L79).
It keeps the pending crossing in memory and refuses another move.
[Retry reads the slot first](web/progress.js#L38-L50).

| What comes back | What the game does |
| --- | --- |
| One lake cleared | Resume at Lake 2. No second write. |
| Three cleared by another device | Resume at Lake 4. Never replace three with one. |
| Still zero | Try to store one using the freshly loaded version. A competing write can still cause a 409 and another visible choice. |
| Unreadable data or unknown schema | Stop writes and leave the existing save intact. |

This rule works because the number of completed lakes can only increase.
For branching stories or spent inventory, a larger number can still lose
the player's choices. See the [checkpoint conflict workflow](../../docs/cloud-save-design.md#revisions-conflicts-and-retries)
and the [Godot starter's chooser](../../sdk/starter/main.gd#L38-L54).

[Pearl Drift in Godot](../pearl-drift/README.md) · [All target 1 requirements](../../docs/sdk/requirements.md) · [Test your game](../../docs/sdk/testing.md)
