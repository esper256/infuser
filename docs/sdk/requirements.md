# What a target 1 game must do

[Choose a target](README.md#choose-the-target) · [Implementation guide](getting-started.md) · [Test these behaviors](testing.md)

These are the player guarantees for SDK 1.0. Apply them to the features
the game actually offers. A game without progress does not need a save
system. A keyboard game can ship with keyboard controls alone.

## Before uploading

Declare `"sdk": {"target": 1}` in `infuser.game.json`. List only capabilities
essential to the game in `sdk.required_capabilities`. Use one hosted
[SDK import](getting-started.md#connect-a-web-game) or the matching Godot
add-on. Wait for the launch context before using player data.

Infuser checks the declaration, host support and export. A missing required
capability can prevent publishing or launching. Those checks cannot tell
whether a game is usable or safe to save. Verify the following in the game.
For a concrete example, compare [Moonhop's declaration](../../examples/moonhop/infuser.game.json#L1-L16)
with [its SDK import](../../examples/moonhop/web/game.js#L1-L12).

## Managed sessions

Keep the title screen and local modes usable while the backend sleeps.
[Connect](../dedicated-sessions.md) with the requested player and session IDs.
Return to a usable choice if the friend left or the table filled. Reconnect
to the same match after interruption. On explicit leave, disconnect the
socket and release its lease. Test with two profiles and check that the
server sends each player only their own private state.
[Sun Vault](../../examples/sun-vault/README.md) implements this flow.

## During play

The last column links to [Moonhop](../../examples/moonhop/README.md) in JavaScript.
For GDScript, see [the same requirements in Pearl Drift](../../examples/pearl-drift/README.md#follow-a-reef-through-the-code).

| When | Required behavior | Why it matters | Moonhop source |
| --- | --- | --- | --- |
| Every launch | After `ready`, call [`lifecycle.mark('interactive')`](api.md#startup-health-reporting) once, as soon as the player can act. A working Retry button or save conflict choice counts. Never delay play for the report. | Only your game knows when its controls work. The signal helps compatibility tests catch updates that leave players stuck loading. | [Load, render and mark](../../examples/moonhop/web/game.js#L55-L84) |
| A game loads or writes progress | Use the launch's [save scope](api.md#progress). Isolate guests. Validate before writing. Block writes after a failed load, unknown schema or unresolved conflict. Show uncertain saves and offer recovery. | A timeout must never turn a returning player's save into a new game. | [Check and recover](../../examples/moonhop/web/progress.js#L8-L21) · [Save](../../examples/moonhop/web/progress.js#L23-L36) |
| The game presents sound or UI | Read [preferences](api.md#preferences) before the first sound. Honor mute, stay silent when mute is unknown, and apply supported text, motion and contrast preferences. | Players should not get a blast of sound or an unreadable first screen. | [Apply settings before sound](../../examples/moonhop/web/game.js#L14-L32) |
| Focus changes or a controller disconnects | [Clear held actions](api.md#controls) and require a fresh press after returning or reconnecting. | A held button must not keep steering or confirm a menu choice on return. | [Reset and require a press](../../examples/moonhop/web/controls.js#L22-L54) |
| Every advertised control method | Make menus, gameplay, recovery and a pause, back or exit route reachable with that method. Provide a way out without browser Escape. [Test the complete path](../game-controls.md). | A player who starts with a controller or touch must be able to finish without a keyboard. | [Bind buttons](../../examples/moonhop/web/controls.js#L1-L20) · [Pause and retry](../../examples/moonhop/web/game.js#L86-L96) |

## Optional integrations

Use the SDK helpers or your engine's equivalent for input and presentation.
The game owns its [prompts and controls](button-prompts.md). Implement [lifecycle requests](api.md#lifecycle)
where safe. A request can be declined or unsupported. Save during play even
if you handle closing requests.

[Achievements and bests](api.md#records) are optional. They may be unavailable
on this launch, even on a host that accepts their definitions. Keep playing
and saving when an optional service is unavailable.
