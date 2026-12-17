# Test a target 1 game

Check the same files you intend to ship. Use disposable profiles and copies
of old saves. Never experiment on a player's only copy.

For interactive testing use [the offline sandbox](sandbox.md). Run
`infuser sdk sandbox .` after building. No installation credentials are
needed. For a quick pass/fail check use the commands below.

## Check the export

Build first. For Vite, run your build script (usually `npm run build`).
The check uses `--web-dir`, then `web_dir` in `infuser.game.json`, then
`dist` for Vite or the project root otherwise. For an existing Godot
project, export Web first and point the check at the folder with
`index.html`. Paths are relative to the project. No check runs build scripts.

```sh
infuser sdk check . --offline
infuser sdk check . --credentials .local/GAME.credentials.json
```

The first checks the declaration, entry point, file budgets and any configured
native bundle. The second also reads publisher capabilities to check host
support. Neither uploads. For preview games, use
`infuser validate-game infuser.game.json` and test each export instead.
With the [HTTP workflow](../publishing-http.md), check the target, capability
list, file limits and stored build receipt directly.

## Exercise startup locally

For a trusted Web export, add `--playtest` to either check. Use Node 24,
Playwright and Chromium. For example, from the project root on Linux or macOS:

```sh
npm install --prefix .local/playtest playwright
.local/playtest/node_modules/.bin/playwright install chromium
export INFUSER_PLAYWRIGHT="$PWD/.local/playtest/node_modules/playwright/index.mjs"
infuser sdk check . --offline --playtest
```

Set `INFUSER_CHROMIUM` to an existing Chromium executable if needed. The
check loads the built game in a hosted frame with disposable storage and
simulated services. It runs your game code until the first interactive
mark. If startup reads a save or the game declares checkpoints, the check
repeats with unavailable saves and verifies that the game reads without
writing before the mark.

The check never presses Retry, commits a checkpoint or reopens a save.
Use [the sandbox recovery walkthrough](sandbox.md#break-a-save-and-recover)
to test those behaviors in a running game.

## Play through the requirements

For a known sequence with expected results, try [Moonhop's first lake](../../examples/moonhop/README.md#try-it)
and compare the [recovery cases](../../examples/moonhop/README.md#what-if-the-save-reply-disappears).

| Exercise | Passing result |
| --- | --- |
| Launch fresh, play, save, close and reopen. Repeat on an old save after an update. | The first usable screen marks interactive once. Progress resumes without changing identity. |
| Launch as a guest, play, then reopen as the owner. | The guest starts fresh. The owner's progress is unchanged. |
| Interrupt startup, then interrupt a save load. Retry both. | Recovery is usable. No default progress overwrites the old save. |
| Edit from two devices. Lose a commit reply. Open a newer save with an older reader. | Conflicts and uncertain writes stay visible. Retries preserve the original commit ID and data where supported. Unknown formats stay intact. |
| Start muted, change text scale, switch away while holding input, reconnect a controller. | No sound escapes before preferences apply. Text fits. Held actions clear and require a fresh press. |
| Use each advertised input method alone. | Menus, play, recovery and exit work. Prompts match the current bindings. |
| Play without optional services. | Progress still saves. Replaying saved facts when available creates no duplicate rewards. |

Test applicable rows in the hosted game. Report what you exercised and any
untested devices or paths. Return to [publish and verify](../agents.md#publish-and-verify).
