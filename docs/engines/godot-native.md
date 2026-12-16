# Native Godot preview

Audience: game authors and their agents.

**Creating a game?** Read this recipe for engine constraints, then return to the
[creation guide](../create-game.md). Skip connection and publishing commands for now.
**Integrating an existing game?** Start with the [publishing checklist](../agents.md),
connect once, then apply this recipe. Return to
[Explicit play modes](../agents.md#explicit-play-modes) and finish that checklist's
saves, artwork, publishing, and handoff steps.

Windows x86-64 and Linux x86-64 (including immutable Linux) use **Infuser Play**, the native app for the Infuser website.
The user installs **Infuser-Play-Setup.exe** or opens **Infuser-Play.flatpak** in their
software center, then presses Play in the website. No manual unzip, copying game
files, terminal commands or per-game installation. The first launch opens the
browser to connect their Google account. Later launches download missing updates
and start the game. Guest play uses a fresh local directory and cloud identity.

This preview supports **client-only single-player Godot/GDScript exports**.
Native multiplayer, ARM desktop clients and macOS are not included. Game updates
and [Infuser Play updates](../play-updates.md) are automatic. Installations from before
companion updates were added need the current installer once. Account data and saves
are retained.
The unsigned Windows preview may show a Windows security prompt. The complete
login-and-play flow has not yet been verified on a physical Windows device.

## Adapt an existing project

Keep its current title screen, project name and gameplay. Copy
`examples/godot-web/addons/infuser` and register `Infuser` as the first autoload.
Put the play modes, SDK requirement, and cloud groups in `infuser.game.json`
as in the [existing-project example](../../examples/godot-existing/infuser.game.json).
Use the same checkpoint calls as the [web recipe](godot-web.md), and the
same reusable conflict chooser. `ready` provides the player and guest identity.
Preview exports use HTTPS and a scoped game credential. For a new Linux-only or Linux and Web game,
use the [target 1 Linux binding](../sdk-versioning.md#linux-play-binding)
and [Godot starter](../sdk-starters.md). Play keeps the credential private.
If the build also ships Windows, keep **all** exports on preview.

Keep Godot project-setting overrides enabled. Infuser Play writes `override.cfg`
beside the launched executable **before any autoload or user:// access**, selecting
a per-server/player/game directory. Guest launches get unique directories, removed
after the game exits. The adapter refuses API access if the actual user directory
does not match. Do not redirect saves to an absolute home path, read another
game's directory, or ignore failed save loads. This is save separation, not an OS
sandbox against a malicious native game.

## Publish Web and Infuser Play together

Use the existing game's credentials and project root for both formats.
Both exports read the same cloud saves; use the same checkpoint and load calls in each export.

Build release presets from the same revision into **separate directories**.
If you export inside the project as shown below, put an empty `exports/.gdignore`
in the parent directory so Godot skips previous exports when importing resources.
Use the [Web export recipe](godot-web.md) for `exports/web/index.html` and its
sibling files. Each desktop directory needs one root executable plus its PCK
and resources. For Windows, disable the console wrapper in the release preset
so the directory contains just one `.exe`. Save the export paths in the project's
`infuser.game.json`. For example, a game that ships all three formats can include
these settings alongside its SDK and save declarations:

```json
{
  "play_modes": ["solo"],
  "solo_runtime": "client_only",
  "web_dir": "exports/web",
  "native_linux": "exports/linux",
  "native_windows": "exports/windows"
}
```

After exporting, run the same command for the first publish and every update:

```sh
infuser publish .local/GAME.credentials.json .
```

Paths are relative to the project root. To override a path for one publish,
pass `--web-dir`, `--native-linux`, or `--native-windows`. Omit `web_dir` and
its flag to have the publisher build the project's Web preset. The CLI packages the
desktop exports, generates their file inventories and hashes, and publishes all
formats as one build under one Library card. Each native ZIP supports up to
128 MiB compressed, 1 GiB expanded, and 1,024 files. The shared native manifest
can occupy up to 256 KiB. Desktop downloads allow four minutes, and a freshly
claimed launch has ten minutes for initial startup.

Older Infuser Play clients keep their compiled-in limits. Existing builds within
those limits still work. Update the client for larger archives or inventories
that exceed its previous size or file-count limits.

On both the compact and expanded game cards, **Play** opens the Web version.
To play on desktop, open the dropdown beside **Play** and choose **Launch in
Infuser Play**. That option appears when the build includes an export for the
player's platform. For a desktop-only game, **Play** opens Infuser Play directly.

Re-export each configured platform before publishing. The saved paths keep the
desktop formats on every update. Removing a native setting removes that format
from the next publish unless you supply its flag. A missing or empty configured
directory stops publication and keeps the active build available. For desktop-only
delivery, set `"native_only": true` or pass `--native-only` with at least one
configured or explicitly supplied desktop export.

## Handoff and update contract

Desktop delivery is a separate **preview v1** protocol, not SDK 1.0 stability.
Google-authenticated Play creates a ten-minute, one-use request. Device pairing
uses a verifier held by the app and an explicit signed-in browser approval; the
device credential belongs to that account. Another player's launch cannot be
claimed with it. Revoking a device or disabling membership prevents new claims.
The long-lived credential stays in the companion's private application data;
games receive only their scoped, heartbeat-renewed launch token.

The companion verifies archive and per-file hashes, rejects path traversal,
symlinks and undeclared files, and atomically installs a complete version. Each
run gets its own copy, so a new update cannot replace a running game's files.
Corruption leaves the old cached version intact and reports an error. A failed
update never silently substitutes a different version or player identity.
