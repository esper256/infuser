# Infuser SDK 1.0 for game authors

**Target 1** asks Infuser to keep the same launch, identity and save behavior
across host updates. A game can keep working even if its source disappears.
Your game still decides what progress means and when the player can act.

[Player requirements](requirements.md) · [First integration](getting-started.md) ·
[API reference](api.md) · [Play offline](sandbox.md) · [Test a build](testing.md) · [Upgrade an existing game](../sdk-upgrades.md)

## Explore working games

| Example | Follow the code |
| --- | --- |
| [Moonhop · JavaScript](../../examples/moonhop/README.md) | [Draw controller prompts](button-prompts.md) and [recover a lost save reply](../../examples/moonhop/README.md#what-if-the-save-reply-disappears) with JSON slots. |
| [Pearl Drift · Godot Web](../../examples/pearl-drift/README.md) | [Play offline](../../examples/pearl-drift/README.md#play-offline), interrupt a save and follow the [GDScript checkpoint and conflict workflow](godot.md#save-and-recover). |
| [Stone Run · Bevy WebAssembly](../../examples/stone-run/README.md) | Build a small Rust simulation and use the Web SDK for controls, progress and recovery. |
| [Sun Vault · WebAssembly and Rust](../../examples/sun-vault/README.md) | See a solo game start without a server, then join an exact two-seat table and play with private hands. |

## Choose the target

**Check the whole build.** Target 1 covers solo browser games and
[managed WebSocket sessions](../dedicated-sessions.md) in any browser engine.
This includes server-backed solo and games that only need a server for
multiplayer. The [Unity adapter](../engines/unity-web.md) remains experimental.
Keep the current SDK for peer hosting, legacy server proxies and any build
shipping Infuser Play. Use preview v1 for new games in those categories.

**Check the host before upload.** Use the [publishing connection](../agents.md#connect-once)
to read `GET /api/publisher/capabilities`. Look in `sdk_contract.eligibility.supported`
for `managed_sessions` on games with dedicated sessions or `browser_wasm` on
solo WebAssembly exports without a Godot pack. If the corresponding entry
is absent, keep the current SDK or use preview v1 for a new game.
For eligible exports use the first matching row.

| In `sdk_contract` | New game | Existing game |
| --- | --- | --- |
| `required_target: 1` and `eligibility.required_target_scope: "web_v1"` | Use target 1. | [Upgrade](../sdk-upgrades.md) all eligible Web games before publishing. |
| `required_target: 1` within the [original scope](../sdk-versioning.md#support) | Use target 1. | Upgrade before publishing even a small fix or private beta. |
| `recommended_target: 1` | Use target 1. | Keep the current SDK unless an upgrade was requested. |
| Target 1 in `targets` only | Use preview v1 unless explicitly choosing target 1. | Keep the current SDK unless an upgrade was requested. |
| Contract absent or target unsupported | Use preview v1 if advertised. | Keep the current SDK. If the host cannot accept it, stop before uploading. |

See [manifest examples and capability negotiation](../sdk-versioning.md) for the exact fields.

**Never lower or remove a target to make an upload pass.** Existing games
can still launch. Metadata edits need no rebuild. A normal live update leaves
a separate private beta alone.

## What Infuser provides

Start with the player problem. Add the features your game needs. The
[requirements](requirements.md) explain which behavior players can count on.

| Player need | What the SDK provides | What the game does |
| --- | --- | --- |
| Recognize a player at the table | [Profile pictures and initials](api.md#profile-pictures) | Show the Library portrait for yourself, peers and verified opponents. |
| Play without a second login | [Launch identity and guest isolation](api.md#launch) | Use the supplied identity. Keep guests out of the owner's local data. |
| Resume on another device or after an update | [JSON slots or file checkpoints](api.md#progress) | Load, validate and commit progress at real gameplay boundaries. |
| Recover after a failed save or two devices editing | [Versions, history and conflict choices](../cloud-save-design.md#revisions-conflicts-and-retries) | Keep unsaved work visible and let the player resolve conflicts. |
| Remember settings on this browser | [Device preferences](api.md#preferences) | Keep device choices separate from progress. |
| Start quietly and read the UI comfortably | [Mute, gain, text scale, motion and contrast](api.md#preferences) | Apply preferences in the mixer and UI. |
| Switch controllers or remap buttons | [Input tracking](api.md#controls), [labels and glyphs](button-prompts.md) | Clear held actions, supply bindings and draw prompts. |
| Return from an interruption | [Pause, resume, save and closing requests](api.md#lifecycle) | Respond when safe and save throughout play. |
| Catch broken games before players encounter them | [Startup health reporting](api.md#startup-health-reporting) | Tell Infuser when the game first accepts player input. |
| Recognize accomplishments | [Optional private achievements and personal bests](api.md#records) | Save the facts in your game and report them when available. |

For multiplayer, use the [existing integration recipes](../agents.md#explicit-play-modes)
for presence, Join Friend, rooms and servers. These have separate support
requirements. Return to [publishing](../agents.md#choose-the-integration)
after choosing the SDK.
