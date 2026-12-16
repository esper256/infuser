# Upgrade an existing game to SDK 1.0

Keep the published game's identity, supported formats and save history.
Start with a clean working tree and read the current project's manifest.
Run `infuser sdk init . --engine web --target 1` (or `--engine godot`)
for a proposed declaration. A target change is a separate migration. A
routine update should keep the game's existing declaration.

Compare with a [starter](sdk-starters.md) in another directory. Never copy
the sample game's checkpoint IDs into an existing game. Check an old save
and retry after a failed load, then test in a private beta before promotion.
