# Pearl Drift · a Godot Web game for SDK 1.0

Slide a coral fish through eight reefs. Each arrow press carries you to
the next rock or edge. Collect three pearls per reef. Can you match par?

![Pearl Drift at Sunlit Bay, with three pearls and a path around the rocks](../../docs/sdk/images/pearl-drift.png)

The [game](main.gd) owns the puzzles and keyboard controls. The
[progress script](progress.gd) handles launch, guest play, cloud checkpoints,
conflicts and an optional achievement. The game is silent.

## Play offline

Use the Godot 4.6.3 Standard editor. No Infuser installation, account or
export templates are needed for this step. From the Infuser repository
root, copy the shared add-on and preset once. These are the same four
adapter files and Web preset that `infuser sdk init` supplies.

```sh
game=examples/pearl-drift
mkdir -p "$game/addons/infuser"
cp examples/godot-web/addons/infuser/{infuser.gd,bridge.js,play_pipe.gd,save_conflict.gd} "$game/addons/infuser/"
cp examples/godot-web/export_presets.cfg "$game/"
godot --path "$game"
```

These commands use Bash. You can also copy the files manually, import
[project.godot](project.godot) and press **F5**. This example ignores
the copied files in Git. In your own project, track the add-on and preset
so another author can rebuild the game.

The editor preview keeps progress in memory until you quit. For disposable
cloud saves, run `infuser sdk sandbox examples/pearl-drift --godot` from
the repository root. Use **Godot command** for the [native source run](../../docs/sdk/sandbox.md#pick-the-right-launch)
or **Play Web** after exporting. Web builds require a hosted frame.

1. Press **Enter**, then **Right**. The fish picks up two pearls.
2. Press **Z** to undo, **R** to reset or **P** to pause and resume.
3. From the start, **Right → Up** clears Sunlit Bay in two moves.
   **Enter** starts Salt Flats. Try **Up → Left → Down → Right**.

To practice recovery, close the game and run this with the editor binary.

```sh
godot --path examples/pearl-drift -- --fail-save
```

Clear the first reef. The [preview](progress.gd#L45-L57) interrupts the
first save. Press **Enter** to retry. The clear screen should appear
without another move. This tests your UI and pending state. Only a hosted
test can establish that a cloud save actually survived.

## Check the Web export

Install the matching Web templates, the [publisher](../../docs/publisher-install.md)
and the [browser test tools](../../docs/sdk/testing.md#exercise-startup-locally).
From the repository root, repeat after every edit.

```sh
game=examples/pearl-drift
mkdir -p "$game/export"
touch "$game/export/.gdignore"
godot --headless --path "$game" --export-release Web "$PWD/$game/export/index.html"
infuser sdk check "$game" --offline --playtest
```

Expect the export to reach interactive both on a fresh launch and with
unavailable saves. The check exits automatically. The [settings](infuser.game.json)
select `export` for both checking and publishing. A later publish will
use the last export on disk.

## Follow a reef through the code

| What to look for | Source | Why |
| --- | --- | --- |
| Target 1 and the save layout | [Manifest](infuser.game.json) · [Autoload and viewport](project.godot) | The game requires identity and checkpoints. Its badge is optional. |
| Launch and guest identity | [Connect](progress.gd#L59-L67) | Read the guest flag from this launch. Infuser scopes the same group to a temporary guest or the owner. |
| First usable screen | [Enable input](main.gd#L43-L55) · [Mark once](progress.gd#L29-L32) · [Chooser](progress.gd#L79-L85) | A playable title, Retry or an enabled save choice all count. A loading screen cannot accept input. |
| Preferences | [Reduced motion](main.gd#L87-L91) · [Text and contrast](main.gd#L158-L171) | Skip the glide animation, fit text to the panel and distinguish obstacles without relying on color. |
| Keyboard through recovery | [Focus loss, pause, undo and retry](main.gd#L98-L143) | A held key cannot advance a new screen. Refocusing leaves play paused until the player resumes. |
| A confirmed clear | [Last pearl](main.gd#L92-L96) · [Create checkpoint](progress.gd#L38-L43) · [Commit](progress.gd#L69-L77) | Only completed reefs persist. Keep the same commit ID and data until the server confirms the outcome. |
| Incompatible progress | [Validator](progress.gd#L20-L27) · [Read the saved version](progress.gd#L86-L95) | Accept only schema 1 and an integral count from 0 to 8. Never replace an unfamiliar save with a fresh game. |
| All eight reefs complete | [Report or restore](progress.gd#L94-L97) | Report `deep_diver` only from confirmed progress. Replay keeps all eight clears. |

## Verify on a test game

Use a separate [unpublished beta](../../docs/agents.md#optional-unpublished-beta)
when authorized. A first clear saves `{"schema":1,"cleared":1}` in
`reef` → `route.json`. Reopen as the owner and expect Salt Flats.
A fresh guest should see Sunlit Bay. Reopen as the owner to confirm the
guest's play left the owner's progress alone.

For a conflict, open two copies as the same test player before clearing
a reef. Advance the first, then finish the stale copy's reef. The game
must offer both copies. Use **Tab** to change focus and **Enter** to
choose. Reopen to check which copy survived.

[Godot API](../../docs/sdk/godot.md) · [SDK requirements](../../docs/sdk/requirements.md) · [Moonhop in JavaScript](../moonhop/README.md)
