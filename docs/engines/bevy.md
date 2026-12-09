# Bevy web: build and publish

Audience: game authors and their agents.

**Not a playtested integration.** Infuser has no Bevy adapter and no Rust crate.
This page is a reading of the publisher, the browser SDK, and the player, for one
single-player game built with `wasm32-unknown-unknown` (trunk or bevy_cli). It
does not show that a Bevy game has been published or played on Infuser. Native
Bevy is unsupported. Do not promise support just because the game exports a web
page.

**Creating a game?** Read the constraints, then return to the
[creation guide](../create-game.md). Skip the publish command until the game is
ready to upload.
**Integrating an existing game?** Start with the [publishing checklist](../agents.md).
After this recipe, return to [Explicit play modes](../agents.md#explicit-play-modes)
and finish that checklist. Saves are in [Rust and wasm saves](rust-wasm.md).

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

Without `--bundle-dir`, that bundle is `target/bevy_web`. Publish the directory
whose `index.html` loads the `.wasm`. Publish a release (or size-optimized)
build. A debug wasm is often too large for the per-file limit below.

## Manifest

Put `infuser.game.json` at the project root. For a single-player game:

```json
{
  "title": "The game's name",
  "orientation": "landscape",
  "resolution": "hd",
  "web_dir": "dist",
  "sdk": {"major": 1, "api_major": 1, "required_capabilities": ["identity.v1", "saves.v1"]},
  "play_modes": ["solo"],
  "solo_runtime": "client_only",
  "cross_origin_isolation": false
}
```

Use the game's real title, orientation, and tags. SDK major 1 is still a
preview, not a frozen 1.0. Add `cloud_checkpoints.v1` only when the game uses
[declared checkpoints](../cloud-save-design.md).

Leave `cross_origin_isolation` false for a single-threaded build. If the
manifest omits it, plain web defaults to false, while Godot and any export that
contains a `.pck` default to true. True asks the browser for cross-origin
isolation. A single-threaded Bevy build does not need that, and loads that lack
the matching headers fail. Leave `spa` unset. Plain web defaults it to false,
and an `index.html` fallback hides a missing file.

`"resolution": "hd"` is the default. The player then keeps the iframe inside a
1080p budget and the SDK caps `window.devicePixelRatio`. The CLI inserts that
module at the start of `<head>`. It is deferred, like trunk's wasm module, and
runs first, so Bevy's read of `devicePixelRatio` sees the cap. A classic script
can run before deferred modules and cache the uncapped ratio; keep the wasm
startup as a module after the SDK tag. Set `"resolution": "native"` when the
game already limits its own render buffer, or when it should open at the
display's full resolution. Players
can switch **HD** and **MAX**. See the
[Three.js pixel budget](threejs-vite.md#keep-3d-rendering-fast-on-4k-and-hidpi-displays).

## Publish

From the project root, after the web build:

```sh
infuser publish .local/APP.credentials.json . --web-dir dist
```

`--web-dir` is that built folder, relative to the project or absolute. `web_dir`
in the manifest means the same thing. Do not publish the Cargo root without one
of them. That upload includes source and `target/`.

The CLI inserts `<script type="module" src="/_infuser/sdk/v1.js"></script>` into
the **uploaded** `index.html` when that path is missing. It does not edit `dist/`
on disk. An HTTP upload has to contain the script itself. Uploading `index.html`
without it succeeds with a `missing_sdk_script` warning, and publish then returns
422 until the file contains the path. See [HTTP publishing](../publishing-http.md).

To try a build before anyone else can see it, check `unpublished_beta.version`
on `GET /api/publisher/capabilities` first. If that field is missing, this
Infuser does not support betas: publish normally. Otherwise add `--beta` to the
publish command. Do not combine it with `--preview`. The response `state` is
`beta`. Publish that same build again without `--beta` to make it a normal
public update (`published` or `queued`). Cloud saves written during beta go to
a private bucket for the uploading member. Promote and discard delete that
bucket. They do not copy it onto the published cloud saves, including the
uploader's. The rest of the rules are in
[Optional: unpublished beta](../agents.md#optional-unpublished-beta).

Then finish [Publish and verify](../agents.md#publish-and-verify). Unless an
authorized play session is already available, report launch, save/reload, and
guest checks as untested. Do not describe this recipe as a Bevy playtest.

## Files the upload accepts

Read `max_file_bytes` and `max_build_bytes` from publisher capabilities before
uploading. The current web build limit is **128 MiB per file, 512 MiB per
build, and 8,192 files**. The CLI applies the advertised byte limits and stops
before upload when a file or the total is over them.

- A name that starts with `.` is skipped, and so is `node_modules`. A file ending
  in `.map`, `.credentials.json`, or `.secret` is an error (`remove secrets/source
  maps from export`). Drop source maps from the web folder. Symlinks are rejected.
- The server accepts a path of at most 240 characters made of ASCII letters,
  digits, and `/_-. @()+`, with no empty, `.`, or `..` segment, and not under
  `_infuser/`. Trunk names such as `name-hash_bg.wasm` fit. Unicode filenames do
  not: the upload returns 400.
- `.wasm` is served as `application/wasm`, including a gzip or Brotli response.
  Publishing writes those siblings for `.wasm` (and for js, css, html, json, and
  similar types) up to 64 MiB when the compressed copy is at most 90% of the
  file and at least 4 KiB smaller. A larger file is stored as uploaded.
  Upload the original `.wasm` only. An uploaded `.br` or `.gz` sibling is kept
  as-is and is not regenerated.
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
saves, keyed by player and game, not by build. Follow
[Rust and wasm saves](rust-wasm.md). The sample there is glue to copy, not a
supported library. A Rust crate may come later.

Wire load and save into real checkpoints before handing the game back. Guest
play starts empty. If the hosted session fails, keep that error. Do not open a
local save instead.
