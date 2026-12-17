# Godot web: export, upload, play

Audience: game authors and their agents.

**Creating a game?** Read this recipe for engine constraints, then return to the
[creation guide](../create-game.md). Skip connection and publishing commands for now.
**Integrating an existing game?** Start with the [publishing checklist](../agents.md),
connect once, then apply this recipe. Return to
[Explicit play modes](../agents.md#explicit-play-modes) and finish that checklist's
saves, artwork, publishing, and handoff steps.

For new single-player games, follow the [target 1 Godot starter](../sdk-starters.md)
using Godot 4.6.3 and matching templates. Target 1 has not been verified
with 4.7.2. Use 4.6.3 for the tested path on a new project. Avoid downgrading
an existing project just to change SDK levels. For single-player Web updates, [check the host’s SDK requirement](../agents.md#choose-the-sdk-before-editing) first. The following multiplayer example is
a separate preview.

This preview supports Godot 4.7.2 standard/GDScript with the Compatibility
renderer, using single-threaded or threaded web exports. Physical laptop sleep
and Windows browser testing remain unverified. The [example project](../../examples/godot-web/README.md)
shows saves, guest play, and peer-hosted multiplayer for 2–8 players.

For an existing project with a **Web** export preset and matching Godot export
templates installed on the game-making machine:

```sh
infuser publish /private/game.credentials.json .
```

The CLI detects `project.godot`, finds the Web preset, runs a headless release
export into a temporary directory, and uploads it. Use `--godot godot4` if that
is your executable's name. It does not need Godot on the Infuser server.

First put the actual play modes, SDK requirement, and save declarations in
`infuser.game.json` at the project root, following the linked example. Use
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

For this preview declare SDK major 1 as in the [example manifest](../../examples/godot-web/infuser.game.json).
That file is CLI input: `cross_origin_isolation` moves to the top level of an HTTP
build request, beside `spa`.
Copy [addons/infuser](../../examples/godot-web/addons/infuser), put the `Infuser`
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

Use `call_api("load", {"group": ...})` and `call_api("commit", {"group": ...,
"checkpoint": ...})`; see the example for these preview shapes. Checkpoints
include `expectedRevision`, a stable `commitId` and the complete declared file
set. Preserve the same payload/ID on retry. A conflict preserves both candidates
and must not be called "Saved". `save_conflict.gd` supplies a reusable chooser:
show both checkpoint summaries/timestamps, validate each copy using the game's
schema, and explicitly choose one. Both remain preserved until resolution succeeds.
Cancel leaves the conflict pending; retry uses the same resolution commit ID.

For an existing-project walkthrough, see [Dodge the Creeps](../../examples/godot-existing/README.md).
It adds a best-score checkpoint at game-over while keeping the original gameplay.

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

Guest mode's separate host isolates Godot's browser filesystem; cloud saves have
a separate guest namespace. Local `user://` persistence alone is not cloud saving.
This adapter supports declared JSON and binary checkpoints. Use `Infuser.encode_binary`
and `Infuser.decode_binary` for bytes; see [binary saves](../cloud-save-design.md#binary-files).
It does not scan or automatically sync `user://`.

If the game requires unsupported web features, report the limitation explicitly.
For a client-only single-player game, you can ship this Web export alongside Windows and Linux exports on one Library card. [Publish Web and Infuser Play together](godot-native.md#publish-web-and-infuser-play-together).
