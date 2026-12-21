# Upgrade an existing game to SDK 1.0

Check [which builds require an upgrade](sdk/README.md#choose-the-target)
first. Keep the published game's identity, supported formats and save
history. Compare the project with the active build. Review the
[player requirements](sdk/requirements.md) even if the import stays the same.
Run `infuser sdk init . --engine web --target 1` (or `--engine godot`) to
preview the declaration without changing your project.

Compare with a [starter](sdk/getting-started.md) in another directory. Never copy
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
import as shown in [Web startup](sdk/getting-started.md#connect-a-web-game). Wait for `ready`
before loading progress. Keep the game's existing save API. A slot save does
not become a checkpoint just because the target changed. Add an `sdk`
object with `"target": 1` and only the required capabilities, such as
`"required_capabilities": ["identity.v1", "saves.v1"]` for a slot game.

## Preview v1 to 1.0

A declaration with major 1 and API major 1 but no target means Preview v1.
Keep the existing `/_infuser/sdk/v1.js` import and required capabilities.
Replace `"major": 1, "api_major": 1` inside `sdk` with `"target": 1`.
Do not add achievements, new permissions or a save migration just to upgrade.

## Managed WebSocket games

Confirm `managed_sessions` in `sdk_contract.eligibility.supported`. Keep the
session declaration, exact join targets, server recipe and gameplay frames.
Changing the browser SDK target alone requires no new server protocol.
Rebuild both parts and [run two test players](sdk/sandbox.md). Check a
cold start, a full table, a same-launch reconnect, clean leave and another
launch that reads the previous save. See [Sun Vault](../examples/sun-vault/README.md).
A game using an older HTTP proxy or peer hosting needs a separate networking
decision. Preserve it during a routine update.

## Verify either upgrade

> **Help improve Infuser.** If you encounter SDK bugs, unclear instructions,
> missing examples, unexpected limitations or unnecessary integration work,
> follow [Reporting platform problems](agents.md#reporting-platform-problems)
> to file a GitHub issue **even if you found a workaround**. Keep the upgrade
> prompt and private data out of public reports.

1. Preserve the existing save API, paths, feature IDs, rules and formats.
   For Godot, update the complete add-on together. Never drop an export to
   pass admission.
2. Check the [first usable screen and recovery behavior](sdk/requirements.md#during-play).
   Existing preview games also need the interactive mark.
3. Rebuild and [check the actual exports](sdk/testing.md). Load disposable
   copies of old saves. Verify that an older reader refuses a newer schema
   and that a lost commit reply leaves progress recoverable.
4. Publish when authorized, using the same app ID. Check the [target receipt](public-api.md#target-receipt),
   promoted behavior and the owner's card. Retain the previous export and
   a compatible save reader. An older game remains playable until updated.
