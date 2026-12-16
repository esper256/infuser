# Start a target 1 game

Use a publisher that has `sdk init`. Run these in a parent directory and choose
one implementation. Both starters play Lantern Sprint. They use the same
checkpoint, achievement and personal best IDs so you can follow one save from
the browser to Godot Web. Desktop delivery remains in preview. Replace the sample title and definitions before the
first publish of your own game.

```sh
infuser sdk init lantern --engine web --target 1
infuser sdk check lantern --offline
```

For Godot, install Godot 4.6.3 with matching export templates. The starter
includes the autoload, bridge and export preset.

```sh
infuser sdk init lantern --engine godot --target 1
godot --headless --path lantern --export-release Web "$PWD/lantern/export/index.html"
infuser sdk check lantern --offline
```

A nonempty directory receives a proposed SDK change on stdout only. Keep
existing games pinned until you have a migration and an old-save test.
Neither command publishes, installs tools or runs project build scripts.

## Check the build you will ship

- Offline checks validate the declaration, entry point, file budgets and any
  configured native bundle. They cannot prove that the game calls the SDK.
- Use `infuser sdk check lantern --credentials .local/GAME.credentials.json`
  to compare with the actual host. The only host request reads publisher
  capabilities. A host that cannot retain the target fails the check.
- Add `--playtest` for a **trusted Web export**. Install Node 24, Playwright
  and Chromium as in [Development](development.md). The check runs your
  game in Chromium with disposable storage, a local SDK and simulated
  endpoints. It waits for the game to mark itself interactive. For games
  loading checkpoints at startup, it also simulates a load outage and checks
  that no write precedes recovery UI. A game that loads later or needs other
  services at startup requires its own test harness. This is a smoke test,
  not a security sandbox or a test of live saves.

Play the game in a private beta before promotion. Check the first run, resume,
two conflicting devices, a lost save reply, controller reconnect, mute and exit.
In the starters, a failed load locks play until Retry succeeds. The game keeps
an uncertain write's payload and commit ID in memory for retry. Save at real
progress boundaries because a crash can still discard unsent work.
