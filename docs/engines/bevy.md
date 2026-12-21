# Bevy web: build and publish

Audience: game authors and their agents.

Start with [Stone Run](../../examples/stone-run/README.md), a small Bevy ECS
game using the Web SDK directly. Its browser shell handles input and saves.
A working example does not certify every Bevy renderer, GPU or device.
Native Bevy clients are outside this recipe. For server-authoritative play,
keep the browser export and add a [managed WebSocket server](../dedicated-sessions.md).
[Sun Vault](../../examples/sun-vault/README.md) shows a Rust server and Web
client published together. Use the [target selection table](../sdk/README.md#choose-the-target)
before editing either export.

**Creating a game?** Read the constraints, then return to the
[creation guide](../create-game.md). Skip the publish command until the game is
ready to upload.
**Integrating an existing game?** Start with the [publishing checklist](../agents.md).
After this recipe, return to [Explicit play modes](../agents.md#explicit-play-modes)
and finish that checklist. Saves are in [Rust and wasm saves](rust-wasm.md).
A panic's file and line are not in Infuser's diagnostics. See
[Panics](rust-wasm.md#panics).

## Build a web folder

Use the project's existing tool. Infuser does not run trunk, bevy_cli, or Cargo,
and it does not install a Rust toolchain. `supported_engines` has no Bevy id. A
Cargo project is uploaded as plain web.

Trunk writes `dist/` unless `Trunk.toml` sets another `dist`:

```sh
rustup target add wasm32-unknown-unknown
trunk build --release
```

bevy_cli's deployable site is the bundle, not `target/wasm32-unknown-unknown`:

```sh
bevy build --release web --bundle --bundle-dir dist
```

Without `--bundle-dir`, that bundle is `target/bevy_web/{profile}/{binary}`
(`web-release` and the package name, for `--release`). Publish the directory
whose `index.html` loads the `.wasm`. Publish a release (or size-optimized)
build. A debug wasm is often too large for the per-file limit below.

## Manifest

Check [host policy](../sdk/README.md#choose-the-target) first. A new target 1 solo game can use this `infuser.game.json` at the project root.

```json
{
  "title": "The game's name",
  "orientation": "landscape",
  "resolution": "game_managed",
  "web_dir": "dist",
  "sdk": {"target": 1, "required_capabilities": ["identity.v1", "saves.v1"]},
  "play_modes": ["solo"],
  "solo_runtime": "client_only",
  "cross_origin_isolation": false
}
```

Use the game's real title, orientation, and tags. Add `cloud_checkpoints.v1` only when the game uses
[declared checkpoints](../cloud-save-design.md).

Leave `cross_origin_isolation` false for a single-threaded build. If the
manifest omits it, plain web defaults to false, while Godot and any export that
contains a `.pck` default to true. True asks the browser for cross-origin
isolation. A single-threaded Bevy build does not need that, and loads that lack
the matching headers fail. Leave `spa` unset. Plain web defaults it to false.
When `spa` is true, only a dotless path whose request accepts HTML falls back
to `index.html`. A missing `assets/` file or `.wasm` is still 404.

Use `"resolution": "game_managed"` only after verifying the game's own pixel
budget. Keep the canvas, winit window scale, UI, and pointer coordinates at the
browser's real viewport/DPR. For a 3D game, cap the scene render target at the
lesser of its native physical size and your pixel budget. In Bevy 0.20, try the
[3D main-pass resolution override](https://docs.rs/bevy/0.20.0/bevy/camera/struct.MainPassResolutionOverride.html)
or a bounded scene render texture composited under native-size UI. Measure the
actual target dimensions and frame times; the manifest setting itself does not
limit GPU work. For a 2D game, keep native rendering only if measured performance
is good, or use the game's own bounded render target.

Do not spoof `devicePixelRatio` or remove the browser's resize measurements.
Remove any page script added just to work around Infuser's legacy HD shim after
migrating. Check real buttons near the corners on Chromium at fractional DPR
(e.g. 1.5) and on a large display, including after resize and fullscreen. Test
both WebGPU and WebGL2 if your export offers both.

## Publish

From the project root, after the web build:

```sh
infuser publish .local/APP.credentials.json . --web-dir dist
```

`--web-dir` is that built folder, relative to the project or absolute. `web_dir`
in the manifest means the same thing. Do not publish the Cargo root without one
of them. That upload includes source and `target/`.

Publish the export as trunk wrote it. Infuser adds
`<script type="module" src="/_infuser/sdk/v1.js"></script>` when it serves the
hosted page. It does not edit `dist/` on disk, and publish does not require the
tag. An author tag with that exact `src` is harmless. See
[HTTP publishing](../publishing-http.md).

To hold a build back until you publish it, see
[Optional: unpublished beta](../agents.md#optional-unpublished-beta).

Then finish [Publish and verify](../agents.md#publish-and-verify). Unless an
authorized play session is already available, report launch, save/reload, and
guest checks as untested.

## Files the upload accepts

Read `max_file_bytes` and `max_build_bytes` from publisher capabilities before
uploading. The current web build limit is **128 MiB per file, 512 MiB per
build, and 8,192 files**. The CLI applies the advertised byte limits and stops
before upload when a file or the total is over them. A connection that keeps
sending may take longer than four minutes. Four minutes with no new bytes still
ends the upload. The size and stall limits are in the
[publisher API](../public-api.md).

- A name that starts with `.` is skipped, and so is `node_modules`. A file ending
  in `.map`, `.credentials.json`, or `.secret` is an error (`remove secrets/source
  maps from export`). Drop source maps from the web folder. Symlinks are rejected.
- The server accepts a path of at most 240 characters made of ASCII letters,
  digits, and `/_-. @()+`, with no empty, `.`, or `..` segment, and not under
  `_infuser/`. Trunk names such as `name-hash_bg.wasm` fit. Unicode filenames do
  not: the upload returns 400.
- `.wasm` is served as `application/wasm`, including a gzip or Brotli response.
  Infuser auto-compresses eligible files up to 64 MiB. Files under 8 KiB stay as
  uploaded. Publishing writes `.br` and `.gz` copies for `.wasm` (and for js,
  css, html, json, and similar types) when the copy is at most 90% of the file
  and at least 4 KiB smaller.
  For a `.wasm` or other file over 64 MiB, or when you want stronger compression,
  compress it yourself and upload `name.wasm.br` (and optionally `name.wasm.gz`)
  next to the original `name.wasm`, for example with `brotli -q 11 -k`. Keep the
  original too. Players get the compressed copy automatically and the loader is
  unchanged. Infuser keeps that uploaded copy as-is and does not regenerate it,
  so it must be the compressed bytes of the original beside it. It counts toward
  the 128 MiB per-file limit, the 512 MiB per-build limit, and the installation
  content budget, like any other uploaded file. A copy Infuser writes does not.
  Before compressing, shrink the build: release profile, strip debug info,
  `wasm-opt -Oz`.
- A running game's files are served without a Content-Security-Policy header.
  The player page has its own policy, on the player document. The game iframe is
  same-origin, loaded at `/`, with `allow="fullscreen; autoplay; gamepad"` and
  `allowfullscreen`. Relative and root-relative URLs work, including an `assets/`
  directory. Keep the export's public path relative to `/`.
- The iframe allows autoplay; the browser can still wait for a gesture.
- Do not bind Escape. The browser uses it to leave fullscreen, and Infuser does
  not lock the keyboard. See [Do not bind Escape](../game-controls.md#do-not-bind-escape).
- The player's screenshot button captures the composited viewport with
  `getDisplayMedia`, cropped to that element, in desktop Chrome or Edge. A WebGL
  canvas is included because it is what the iframe paints. The game does not add
  a capture hook, and it does not need `preserveDrawingBuffer`.

## Saves

Each published build has its own origin. `localStorage`, IndexedDB, and wrappers
such as bevy_pkv start empty on the new build. Progress goes through Infuser
saves, keyed by player and game, not by build. Graphics quality, volume, and
similar device preferences go through `Infuser.device` so they survive the
next publish. Follow [Rust and wasm saves](rust-wasm.md), including
[device settings](rust-wasm.md#device-settings).

Wire load and save into real checkpoints before handing the game back. Guest
play starts empty. If the hosted session fails, keep that error. Do not open a
local save instead.
