# Upgrade an existing game to SDK 1.0

Keep the published game's identity, supported formats and save history.
Start with a clean working tree and read the current project's manifest.
Run `infuser sdk init . --engine web --target 1` (or `--engine godot`)
for a proposed declaration. When the host advertises
`sdk_contract.required_target: 1`, include this migration in the next
[supported build](sdk-versioning.md#support), even for a small change.
Otherwise migrate only when requested. A metadata edit needs no build.

Compare with a [starter](sdk-starters.md) in another directory. Never copy
the sample game's checkpoint IDs into an existing game. Check an old save
and retry after a failed load. Use disposable data for these checks.

If you already have the game's saved connection, use it directly. You
don't need another prompt, setup code or player login. Verify the build
ID in publisher metadata and read that build's manifest before editing.

An uploader starting a new agent session can expand the SDK section on
the full Library card and copy the upgrade prompt. It describes the
displayed build and contains no setup code, token or player data.

## Legacy to 1.0

A missing `sdk` means Legacy. Find the legacy script tag, imports, engine
bridge and any copied helpers. Replace them with a single versioned runtime
import as shown in [SDK versioning](sdk-versioning.md). Wait for `ready`
before loading progress. Keep the game's existing save API. A slot save does
not become a checkpoint just because the target changed. Add an `sdk`
object with `"target": 1` and only the required capabilities, such as
`"required_capabilities": ["identity.v1", "saves.v1"]` for a slot game.

## Preview v1 to 1.0

A declaration with major 1 and API major 1 but no target means Preview v1.
Keep the existing `/_infuser/sdk/v1.js` import and required capabilities.
Replace `"major": 1, "api_major": 1` inside `sdk` with `"target": 1`.
Do not add achievements, new permissions or a save migration just to upgrade.

## Verify either upgrade

1. Confirm the intended installation supports target 1. Compare the existing
   project against the published build and keep every launch format. For
   Godot, update the complete add-on together. Keep Linux desktop,
   Windows and Unity projects on
   their existing path until those adapters are verified. Never drop an
   export to pass admission.
2. Mark interactive when the player can act, including a recovery choice.
   Load known old progress. On unavailable, conflict or newer schema, block
   writes until resolved. Retry uncertain writes with the same ID and payload.
   Keep feature IDs, best rules, save paths and multiplayer protocols stable.
3. Rebuild each export. Run `infuser sdk check . --offline` and
   `infuser sdk check . --credentials .local/GAME.credentials.json`.
   Exercise real controls, guest play, reconnect and save recovery. Use
   disposable copies of old saves. Test imports from the hosted game.
4. Publish when authorized, using the same app ID. Check the target receipt,
   promoted behavior and the owner's card. Retain the previous export and
   a compatible save reader. An older game remains playable until updated.
