# Godot web: export, upload, play

Audience: game authors and their agents.

**Creating a game?** Read this recipe for engine constraints, then return to the
[creation guide](../create-game.md). Skip connection and publishing commands for now.
**Integrating an existing game?** Start with the [publishing checklist](../agents.md),
connect once, then apply this recipe. Return to
[Explicit play modes](../agents.md#explicit-play-modes) and finish that checklist's
saves, artwork, publishing, and handoff steps.

## Single-player Web game on SDK 1.0

[Choose the SDK for every export](../sdk/README.md#choose-the-target).
For a new client-only game you can start without an account. Use Godot
4.6.3 Standard with the matching Web export templates and the Compatibility
renderer. Check compatibility before changing an existing project’s engine version.

1. [Generate and export the starter](../sdk/getting-started.md#try-a-working-game).
   Keep its complete add-on, autoload and Web preset together. The starter includes the bridge. For an existing game, generate the starter in an empty
   sibling directory and follow [Add the bridge](#add-the-bridge).
2. [Wire up GDScript](../sdk/godot.md). Start with a save group, the
   first playable screen and Retry. See [Pearl Drift](../../examples/pearl-drift/README.md)
   for a complete game you can play offline.
3. Give the game its own title in both `project.godot` and `infuser.game.json`.
   Replace the starter's save names and optional records before the first
   release. Keep existing games' IDs and save paths. Compare the
   [example settings](../../examples/pearl-drift/infuser.game.json).
   For solo play the CLI defaults `solo_runtime` to `client_only`.
   Set the intended `orientation` explicitly. Check [render size and controls](../agents.md#saves-and-presentation)
   before setting `resolution` to `game_managed`. The offline check can
   accept defaults without testing your layout.
4. Re-export after each edit. [Check the export](../sdk/testing.md#exercise-startup-locally)
   and try the first checkpoint and recovery. Leave [publishing](#publish-the-web-export)
   until the user wants an upload.

For multiplayer use the [separate preview](#multiplayer-preview).
For a build that includes Infuser Play, follow [the dual-export guide](godot-native.md#publish-web-and-infuser-play-together).

## Publish the Web export

**Check which files you will upload.** The starter sets `"web_dir": "export"`.
If `--web-dir` or `web_dir` is present, the CLI uses those existing files
(the flag wins). Run the Godot export again before publishing, even for a
one-line script change.

With **neither** directory set, a Godot project with a **Web** preset
and matching templates can export as part of publishing.

```sh
infuser publish /private/game.credentials.json .
```

The CLI detects `project.godot`, finds the Web preset, runs a headless release
export into a temporary directory, and uploads it. Use `--godot godot4` if that
is your executable's name. It does not need Godot on the Infuser server.

First put the actual play modes, SDK requirement, and save declarations in
`infuser.game.json` at the project root, following the example for your target. Use
`--solo` only for genuinely single-player games.

For an already-exported game, still pass the project root so declarations and
artwork are included:

```sh
infuser publish /private/game.credentials.json /path/to/project --web-dir /path/to/export
```

Keep `index.html`, `.pck`, `.wasm`, JS, and other exported files together.
Root-relative paths work. `.pck` exports automatically enable COOP/COEP for
threaded exports; set `cross_origin_isolation` explicitly in `infuser.game.json`
if the export needs different behavior. An HTTP build request sends that flag at
the top level of the body, not inside `manifest`. Missing WASM/assets return 404. Large
assets support HTTP range requests. Current limits: 128 MiB per file, 512 MiB and 8,192 files per build.
Files above 64 MiB are not auto-compressed. Read the target installation's advertised `max_file_bytes` and `max_build_bytes` before integration; these limits can differ on older installations. If a Godot `.pck` exceeds the live per-file limit, don't split or modify the export just to get an upload accepted: reduce assets through the normal Godot build pipeline if appropriate or ask the operator about increasing the limit.

For eligible files up to 64 MiB, publishing stores gzip and Brotli copies of the large engine files beside the
originals: the WebAssembly module, the engine JavaScript, and the `.pck` when
the copy is actually smaller. Browsers that accept those encodings download the
smaller copy. Godot still receives the original bytes, and its loading bar uses
the file sizes recorded in the export. A byte-range request, and a browser that
does not accept compression, receive the original file. Upload the export as
Godot wrote it. For a file over 64 MiB, or for stronger compression, you may
also upload `name.br` (and optionally `name.gz`) next to the original. Infuser
keeps that copy as-is and does not regenerate it. Players get it in place of
the original, and it counts like any other uploaded file. Cross-origin isolation headers stay the same on these responses.

## Add the bridge

For an existing target 1 game, copy `addons/infuser` from the generated
Godot starter. Keep its `play_pipe.gd` file even for Web because the
autoload preloads it. Compare the starter's `project.godot` and
`export_presets.cfg` with yours before merging settings.

Put the `Infuser`
autoload before game autoloads, and include
`addons/infuser/*.js` in the Web preset's non-resource include filter. The bridge
is packaged in the PCK and imports `/_infuser/sdk/v1.js` on the game's origin.
It retains callbacks and returns explicit results. Connect it at the game's
existing load/checkpoint boundary; keep simulation and multiplayer in GDScript.
Never call `Infuser.call_api(...)` inside `_process` or `_physics_process`.

Upload the export as Godot wrote it. Infuser adds the SDK module when it serves
`index.html`. A Web preset `html/head_include` that already contains
`<script type="module" src="/_infuser/sdk/v1.js"></script>` is optional and
harmless.

## Rendering

For 3D games, keep WebGL2 (`gl_compatibility`) render resolution bounded on 4K
and HiDPI displays: set `window/stretch/mode="viewport"` (or pair
`window/stretch/mode="canvas_items"` with `display/window/dpi/allow_hidpi=false`
and a bounded `rendering/scaling_3d/scale`) at a `1920 × 1080` or `1280 × 720`
base viewport so full-window browsers do not shade 8.3 million 3D pixels per frame.
To keep desktop builds unchanged, set the feature override
`window/stretch/mode.web="viewport"` in `project.godot` instead of changing
`window/stretch/mode`. Godot applies a `.web` override on web exports only.
Infuser does not read `project.godot`. After verifying the Web export's actual
render target and input on a large/HiDPI screen, set `"resolution": "game_managed"`
in `infuser.game.json`. Godot controls the render size; the Infuser player does
not change the iframe, DPR, or WebGL context options and does not offer HD/MAX.

## Cloud progress

Follow the [GDScript checkpoint workflow](../sdk/godot.md#save-and-recover).
Guest launches have their own browser filesystem and temporary cloud
namespace. The adapter does not scan or sync `user://`. See
[binary saves](../cloud-save-design.md#binary-files) for encoded files.

For an existing-project walkthrough, see [Dodge the Creeps](../../examples/godot-existing/README.md).
It adds a best-score checkpoint at game-over while keeping the original gameplay.

## Multiplayer preview

The [Lantern Lake project](../../examples/godot-web/README.md) uses Godot
4.7.2 Standard/GDScript with the Compatibility renderer and single-threaded
or threaded Web exports. Its [preview manifest](../../examples/godot-web/infuser.game.json)
and [peer add-on](../../examples/godot-web/addons/infuser) cover guest play
and peer-hosted multiplayer for 2–8 players. Physical laptop sleep and
Windows browser testing remain unverified.

For co-op, copy the current peer addon and require `peers.rooms.v1`. Set
`multiplayer.max_players` from 2 through 8. Use `await peers.create()` for Play
and an unchecked Play Solo checkbox for local play. Each host gets a separate
room. Players share one star: every member relays via the host and through TURN
when ICE selects it, so keep packets small. A two-player game needs the
manifest change and a remote-state dictionary; follow
[Upgrading a two-player game](godot-multiplayer.md#upgrading-a-two-player-game).
A host that needs setup time can start closed with `await peers.create(false, false)`.
Call `await peers.set_joinable(true)` when friends can enter and
`await peers.set_joinable(false)` to close admission. The default is open.

Declare `launch_intents: ["join_friend"]` for supported peer-hosted games. Consume
the intent once at startup and pass it to the Godot peer adapter as
`peers.join(false, intent)`; this is GDScript, not the JavaScript SDK signature. A stale
target must return to the title screen, never retry as a new host. Ordinary Play
still opens the game's normal title screen.

If the game requires unsupported web features, report the limitation explicitly.
