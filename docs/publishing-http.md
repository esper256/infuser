# Publish using tools already on the machine

Audience: game authors and their agents.

The publishing API is a supported route, not an emergency workaround. An agent
on macOS or Windows can publish with `curl` and its existing JSON/file tools,
without installing Infuser, Rust, Docker, or a Linux environment. This replaces
the **upload tool**, not the game's engine, build, or SDK integration.

Use this page at two points in the [main agent guide](agents.md):

- At step 1, complete **Connect once** below, then return to the main guide's
  [connection step](agents.md#connect-once), item 4, to read capabilities.
- At step 5, follow **Prepare the existing game** and **Upload and publish** below
  using the integration you already made. Then return to
  [Publish and verify](agents.md#publish-and-verify) for metadata and the user handoff.

Do not consume another setup code or repeat the integration when returning here.

The examples below use a POSIX shell (including macOS). Windows agents can use
`curl.exe` with equivalent paths/quoting. The agent prepares and reads JSON using
its file tools or an already available project runtime; `jq` and Python are not
prerequisites. For curl 7.76 or newer, `--fail-with-body` preserves the error response while returning a nonzero exit status. On older curl, capture the body to the private output file and check the HTTP status explicitly with `--write-out '%{http_code}'`. Read the saved error body on HTTP 4xx/5xx; redact secrets before sharing diagnostics. Do not parse JSON with regular expressions. Never ask the user to
copy permanent tokens, install a toolchain, or construct these requests manually.

## Connect once

1. Reuse an existing connection to this Infuser if the project has one. Keep its
   immutable app ID even if a new prompt reserves another. Otherwise use the API
   origin and app ID in the copied prompt. Require an HTTPS origin with no path,
   credentials, query, or fragment; do not guess the server from the repository.
2. Ignore `.local/` and `*.credentials.json` in Git **and exports**. Use private
   permissions (`umask 077` before creating files on Mac/Linux; a user-only ACL on
   Windows). Reserve a new `.local/APP.credentials.json` without overwriting an
   existing file, before consuming the setup code. Only one connect attempt may
   run at a time for this game.
3. Write `.local/claim.json` privately with `{"token":"HEX_SECRET","app_id":"APP"}`,
   taking `HEX_SECRET` from the prompt after stripping `infuser_setup_`. Never put
   that value in a command argument, transcript, console output, or Git commit.
4. POST once, capturing the response privately:

```sh
umask 077
# API contains only the HTTPS origin from the prompt; no secret.
curl --silent --show-error --fail-with-body --proto '=https' \
  --header 'Content-Type: application/json' \
  --data-binary @.local/claim.json \
  --output .local/claim-response.json "$API/api/publisher/claim"
```

Check exit status before reading JSON. Verify the returned `api_url` and `app_id`
exactly match the requested origin and app ID, and that `token` is a nonempty
string. Save the whole successful response in the reserved credentials file
(mode 600), then remove the temporary claim and response files. The resulting
connection also works with `infuser publish` if the CLI is installed later.

A code is single-use and lasts three hours. Failures keep `error` as text and add `code`: `invalid` (401, not a current code), `already_used` (401, this code was consumed), or `expired` (410). For `already_used`, look for existing credentials for that app, including other project directories on the machine. Do not reuse them unless the user confirms it is the same game; otherwise ask the user to use **Refresh code** for that app. Each Add-a-game prompt reserves a new app ID, so pasting several prompts for the same project leaves unused reservations. Reuse the existing connection and ignore the new code. If the request times out
after the server consumed it and no complete response was saved, a fresh setup
code is needed. Do not blindly retry a claim or discard a successful response.

## Private authentication config

For subsequent requests, create a private `.local/publisher.curl` containing
`header = "Authorization: Bearer TOKEN"`, substituting the stored token using
file tools, not shell interpolation into a visible command. Validate that it is
the expected hexadecimal token; never accept embedded quotes or line breaks.
Keep this file mode 600. Examples use `--config` so the secret stays out of the
process argument list. Do not use `-v`, shell tracing, `--location`, `--insecure`,
or print credentials. Delete temporary auth files when done; retain the permanent
credentials for updates. Use the validated connection's origin/app ID below.

## Prepare the existing game

```sh
curl --silent --show-error --fail-with-body --proto '=https' \
  --config .local/publisher.curl \
  --output .local/capabilities.json "$API/api/publisher/capabilities"
```

Check the advertised SDK majors, capabilities, runtime support, and limits. Compare the expected export's largest file, total bytes and file count with the live limits before investing in integration.
Use the project's existing build command. Work from its **complete exported web
directory**, never the repository root by accident. For a plain HTML game, stage
only runtime files in a separate export directory. Preserve the game's name.

When capabilities list `game_metadata.orientations`, include the game’s intended
`portrait` or `landscape` layout in the build manifest. Omission defaults to landscape.

Prepare `.local/build.json` with the actual game's manifest. The project's `infuser.game.json` is a CLI input, not a ready-made HTTP `manifest`. In particular, put `cross_origin_isolation` and `spa` at the request's top level, not inside `manifest`; add `schema_version` and the connected `app_id` to the manifest. Likewise, `server` or `server_recipe` belongs at the request level. Keep orientation, resolution, tags, SDK, play modes and declared save features inside `manifest`.

A manifest accepts only these fields: `schema_version`, `app_id`, `title`, `orientation`, `resolution`, `sdk`, `tags`, `play_modes`, `solo_runtime`, `multiplayer`, `launch_intents`, `server_start`, `cloud_saves`, `sessions`, and `server_connection`.

[Choose the SDK from the host response and complete export](sdk/README.md#choose-the-target)
before staging files. Check `required_target` first. If it applies,
[upgrade](sdk-upgrades.md) even for a small update or private beta.
Otherwise keep the current SDK on routine updates. Both examples below
assume a target 1 game. Confirm the stored declaration before promotion.

Minimal single-player web example (replace APP and title, add real tags and feature declarations):

```json
{
  "manifest": {
    "schema_version": 1,
    "app_id": "APP",
    "title": "The Game's Existing Name",
    "orientation": "landscape",
    "play_modes": ["solo"],
    "solo_runtime": "client_only",
    "sdk": {"target": 1, "required_capabilities": ["identity.v1"]}
  },
  "server": null,
  "spa": false,
  "cross_origin_isolation": false
}
```

Use `spa:true` only for a client-side router that needs an index fallback; follow
the Godot recipe for cross-origin isolation. Do not declare a multiplayer game
as single-player to get it uploaded. Follow [cloud saves](cloud-save-design.md)
and [multiplayer](agents.md#explicit-play-modes) for the actual features.

Single-player Godot web game with two JSON checkpoints:

```json
{
  "manifest": {
    "schema_version": 1,
    "app_id": "APP",
    "title": "The Game's Existing Name",
    "orientation": "landscape",
    "resolution": "game_managed",
    "tags": ["adventure", "3d"],
    "play_modes": ["solo"],
    "solo_runtime": "client_only",
    "sdk": {
      "target": 1,
      "required_capabilities": ["identity.v1", "cloud_checkpoints.v1"]
    },
    "cloud_saves": {
      "groups": [{
        "id": "progress",
        "label": "Progress",
        "files": [
          {"path": "progress.json", "format": "json"},
          {"path": "settings.json", "format": "json"}
        ]
      }]
    }
  },
  "server": null,
  "spa": false,
  "cross_origin_isolation": false
}
```

Replace APP, the title, tags, and save paths. A threaded Godot export sets
`cross_origin_isolation` to true. For a tested game-owned render budget, use
`"resolution": "game_managed"` only when `game_metadata.resolutions` advertises
it. `hd` (the omission default) and `native` keep the legacy player modes. See
the [engine guidance](agents.md#saves-and-presentation).

Upload the engine's UTF-8 `index.html` as the exporter wrote it. Infuser adds
`<script type="module" src="/_infuser/sdk/v1.js"></script>` when it serves a
hosted build inside the player, or `/_infuser/sdk.js` for a legacy manifest.
Put the tag in the file only if you want it there. An exact module tag is left
unchanged, and a tag is not required to publish. A page over 4 MiB, or a
UTF-16 page, is not injected. Current helpers still work. Only an older build
whose bundled helper looks for the script tag needs
`<script type="module" src=...>`. The upload
response is the path and size. Integrate the runtime APIs the game actually
uses. The served script keeps the hosted session alive. It does not implement
saves or multiplayer by itself.

For a managed Node server, follow the [Node recipe](engines/node-server.md) and
require `server_packaging.enabled`. In the build request, replace `server:null`
with `server_recipe` containing the recipe fields (`runtime`, `node_major`,
`entry`, `health_path`, and any resource limits). **Omit `dir`**: it is a CLI-local
folder setting, not an API field. Use the game's actual play modes and
`server_start:"on_demand"` in its manifest. Do not send both a staged image server
and a source recipe.

For a [compiled server](dedicated-sessions.md#deploy-a-dedicated-server),
require an advertised executable recipe. Use `runtime: "executable"` with
its exact `platform` and omit `node_major` and `dir`. Upload the static
binary at the declared `entry` path in the private server files.

## Upload and publish

Choose a fresh lowercase slug build ID beginning with a letter, at most 48
characters (for example `b-` plus a timestamp and random hex suffix). Keep the
same build ID while resuming this upload; use a new one for the next update.
Set `BUILD_URL` to `$API/api/publisher/apps/$APP/builds/$BUILD` with validated IDs.

```sh
curl --silent --show-error --fail-with-body --proto '=https' \
  --config .local/publisher.curl --request PUT \
  --header 'Content-Type: application/json' --data-binary @.local/build.json \
  --output .local/build-response.json "$BUILD_URL"
```

An app holds 12 builds. A valid create at that cap retires the oldest build storage
cleanup could already remove, ignoring only the 7-day draft age and the 24-hour
grace, including in report mode. It leaves the live build, its predecessor (the
two newest successful builds if the app is unpublished), a beta, a queued or
in-progress server build, and anything in use or with a live launch. If none can
go, the response is 413. Delete an unused build with `DELETE` on `$BUILD_URL`
(`DELETE /api/publisher/apps/APP/builds/BUILD`) and retry.

Require success before proceeding. Enumerate **every** runtime file in the export.
Reject symlinks and exclude credentials, `.local`, hidden files, source maps,
`node_modules`, and art masters. Upload only the validated delivery artwork at
`infuser-art/card-hero.webp`; see the [art guide](card-art-guide.md). Check the
[file/count/size limits](public-api.md#publisher-credentials) before uploading.

Optionally [request file reuse](public-api.md#reuse-unchanged-files) on a
supporting host. Send the entire export inventory in batches to
`$BUILD_URL/reuse`. Skip PUTs only for distinct paths confirmed in the
corresponding batch. Stop on a failed request, invalid reply or changed
export. Even if every file matches, complete the publish step below.

For each remaining file use its path relative to the export as `UPLOAD_PATH`, URL-encoding
each path segment individually while preserving directory separators. Quote
local paths so spaces work. `EXPORT_FILE` is the corresponding local file path.

```sh
curl --silent --show-error --fail-with-body --proto '=https' \
  --config .local/publisher.curl --request PUT \
  --header 'Content-Type: application/octet-stream' --data-binary "@$EXPORT_FILE" \
  --output .local/upload-response.json "$BUILD_URL/files/$UPLOAD_PATH"
```

Check **every** upload's exit status and response. On interruption, GET
`$BUILD_URL` to inspect the inventory and resume the same draft; don't activate a
partial build.

For a managed server, also upload each server source file to
`$BUILD_URL/server/files/$UPLOAD_PATH`, using the same raw-file PUT pattern.
Keep paths relative to the private server folder. For Node, include package/lock files and
shared modules. Exclude credentials, hidden files and `node_modules`. These files
are private and must not be sent to the public `/files/` endpoint.

POST `$BUILD_URL/server-build` without a body to seal the client/server inputs and
queue packaging. Poll GET on that URL about once a second until `ready` or `failed`.
Use a bounded wait; on timeout, report the existing build ID and resume checking
that job. Do not publish before `ready`. Read `logs`/`error` on failure and follow
[server diagnostics](server-diagnostics.md). Changed source requires a new build;
repeating finalization of unchanged inputs does not create a duplicate job.

For target 1, GET `$BUILD_URL` and compare the stored `manifest.sdk` with
your declaration, allowing for [resolved defaults](sdk-versioning.md#support).
Check the [target receipt](public-api.md#target-receipt). Stop before
promotion if the receipt is missing or the declaration differs.

Once all files and any server packaging are ready, write `.local/publish.json` containing
`{"listed":true}` (`false` for admin-only previews), then:

```sh
curl --silent --show-error --fail-with-body --proto '=https' \
  --config .local/publisher.curl --header 'Content-Type: application/json' \
  --data-binary @.local/publish.json \
  --output .local/publish-response.json "$BUILD_URL/publish"
```

A 409 whose JSON `code` is `duplicate_title` means this is the first publish of a
new game and its title matches an existing game in this group, including a hidden
one. `matches` lists that game's title, id, slug, and `hidden` flag. Publish the
update to the existing app instead. The draft build is unchanged. Retry this same
publish with `"allow_duplicate_title": true` in `.local/publish.json` only when a
separate copy is intentional. An update to a game that already published does not
return this code. Titles match after trimming whitespace and ignoring case.

The host enforces the target requirement at publish time when it can
inspect all files. If a 422 identifies a required upgrade, [migrate](sdk-upgrades.md)
and submit a new build.
An ordinary publish leaves any separate beta and its saves intact.

Outside that requirement, removing or lowering the active target returns HTTP 409.
Restore the declaration and rebuild. See [SDK rollback](#sdk-rollback)
only for a deliberate return to an earlier release.

Optional, and not the normal path: if `capabilities.unpublished_beta.version` is
present and the user wants to try the build privately first, send `"beta": true`
as well. `state:"beta"` means only the uploading member can play it. Publish that
build again without `beta` to make it public, or `DELETE` `$API/api/publisher/apps/$APP/beta`
to discard it. See [Unpublished beta](agents.md#optional-unpublished-beta).

Inspect the response: `state:"queued"` means a managed server or peer session is
still active. The update waits for shutdown/session end; do not call it live yet.
If this build drops multiplayer or a game server that the current live build has,
the response includes a `warnings` entry with `code: "drops_live_hosting"`. The
publish still succeeds so an intentional solo update can proceed. Check that
warning, and `capabilities.active_build` before uploading, against the modes this
game is supposed to keep.
GET `$BUILD_URL` for `publication_state` and check metadata with the publisher
credential. A queued build can become `paused` when the host changes SDK
policy. It resumes when allowed. A `failed` queued update needs an explicit
publish retry or a replacement build. Both states keep the live game open
to new matches. This verifies publication without a Google login. Run available local
checks; exercise live Play, saves/guest mode, and multiplayer only if an authorized
game test session is already available. Otherwise, mark live gameplay untested
and finish. Do not ask the user to log in for your automation or share Google
account access. Link to the connection's Infuser website origin so they can play
themselves. See [verification and handoff](agents.md#publish-and-verify).
After first publication, save a factual description via the [metadata API](game-metadata.md)
and either upload a spec-compliant cover or store an `art_prompt` for later
fulfillment by an Infuser art agent. Complete publication, not just file uploads.
Publishing also stores gzip and Brotli copies of eligible WebAssembly, JavaScript,
text, and Godot pack files up to 64 MiB when compression is beneficial. For a
larger file, or for stronger compression, you may upload your own `name.br`
(and optionally `name.gz`) next to the original, for example with
`brotli -q 11 -k`. Keep the original. Players get that copy in place of the
original by content negotiation, and the loader is unchanged. Infuser keeps the
uploaded copy as-is and does not regenerate it, so it must be the compressed
bytes of the original beside it. It counts toward the 128 MiB per-file limit,
the 512 MiB per-build limit, and the installation content budget, like any other
uploaded file. A copy Infuser writes does not. Unity exports that already use
encoded filenames, such as `Build/game.wasm.br`, are different: upload those
filenames exactly as exported. See the [Unity recipe](engines/unity-web.md).

Use the same credentials/app ID and a fresh
build ID for each future “update it on Infuser.”

Report platform trouble following [the agent issue instructions](agents.md#reporting-platform-problems).
Redact tokens, setup prompts, private hostnames, and player information from
public issues; include the failing stage, status, sanitized error, and versions.

## SDK rollback

After the uploader explicitly requests a rollback and you verify the older
build can read current saves, POST `{"allow_sdk_downgrade":true}` to the
retained build's `/publish` route. Include the intended `listed` value.
Only a retained build known to have been live can use this exception.
A private beta or queued upload alone never qualifies. When upgrading from
a host without this history, Infuser can establish only the then-current live
release. Under `require`, an unverified older build that needs target 1
returns HTTP 422 even with confirmation. Choose a verified fallback or
publish a compatible update. The active build stays unchanged.
The confirmation applies only to that promotion, including if it is queued.
Holding a private beta does not authorize its later promotion. Never add
this flag to ordinary publish requests or automatic retries.
