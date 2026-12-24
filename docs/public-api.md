# Public platform API

Audience: game authors and API tool authors.

For a new game, start with the [creation guide](create-game.md); for an existing
game, follow [integration and publishing](agents.md). This page supplies
low-level building blocks for custom tools outside the game SDK. Return to the checklist
after looking up the request you need here.
All bodies/responses are JSON unless noted.
See the [SDK selection table](sdk/README.md#choose-the-target) before
publishing and the [game API](sdk/api.md) for browser calls.
Every signed-in Library card includes `sdk_level` for the displayed build:
`1.0` when that build targets SDK 1.0, `Preview v1` for an older preview
declaration, and `Legacy` when the build declares no SDK. A held update beta
does not change this label; the card keeps the live published build. Only the
uploader sees the optional `sdk_update` field on their home Library card. It
describes the displayed build's version and any [upgrade path](sdk-upgrades.md).
When `sdk_contract.required_target` is 1, the uploader sees
`sdk_update.required: true` for older games in the [mandatory scope](sdk-versioning.md#support).
Publishers can stage files, but publishing a mandatory-scope
legacy or preview build returns 422. The existing build remains playable.
Game routes below use major 1 under `/_infuser/api/v1`; older unversioned routes
remain available for existing builds.
Public traffic goes through HTTPS/Caddy; `/v1/*` is still private to the host.
Member-only [chat and notification APIs](chat-api.md) are
separate from the game SDK and publisher credentials.

## Publisher credentials

For a complete upload using existing tools, see [Publishing over HTTP](publishing-http.md).
This is a supported alternative to the CLI, including on Mac and Windows.

An admin can create an app-scoped connection file. An invited player can
create a new game through **Add a game**, then copy a prompt containing an opaque,
single-use setup code valid for three hours. The agent runs `infuser connect --server
HTTPS_ORIGIN --app APP`, supplying the code on stdin. The CLI exchanges it once
and stores `.local/APP.credentials.json` with private permissions. Each file
contains `api_url`, `app_id`, and `token`. Use `Authorization: Bearer TOKEN`.
Credentials can publish only their game, cannot read player saves, invite members,
or control the host. Admin revocation and member disabling take effect immediately.

Publishing requests can return `503` with `Retry-After` when upload capacity is
busy. Wait that many seconds and retry the same request. The publisher CLI does
this automatically with a bounded retry count. A lost connection is different:
inspect build status before deciding whether to repeat an operation.

| Method | Route | Action |
|---|---|---|
| GET | `/api/publisher/capabilities` | Supported runtimes, architecture, limits. When this app already has a build, `active_build` reports its `play_modes` and whether it has a `server`. |
| POST | `/api/publisher/claim` | Exchange a setup code for permanent app-scoped credentials |
| GET | `/api/publisher/tags` | Current tag catalog |
| PUT | `/api/publisher/apps/APP/slug` | Rename the durable URL; preserve old aliases |
| PUT | `/api/publisher/apps/APP/tags` | Set this game's tags |
| GET / PATCH | `/api/publisher/apps/APP/metadata` | Read/edit title, description, art prompt, and supported [input methods](game-metadata.md#input-methods) |
| PUT / DELETE | `/api/publisher/apps/APP/card-art` | Upload/clear a cover override without a build |
| PUT | `/api/publisher/apps/APP/builds/BUILD` | Create immutable build draft |
| GET | same | Inspect metadata, uploaded file inventory and the [target receipt](#target-receipt) |
| POST | `/api/publisher/apps/APP/builds/BUILD/reuse` | Optionally [reuse unchanged files](#reuse-unchanged-files) in a draft |
| PUT | `/api/publisher/apps/APP/builds/BUILD/files/PATH` | Upload raw file body |
| PUT | `/api/publisher/apps/APP/builds/BUILD/server/files/PATH` | Upload private managed-server source |
| POST / GET | `/api/publisher/apps/APP/builds/BUILD/server-build` | Seal/queue server packaging, or inspect its state/logs |
| GET | `/api/publisher/apps/APP/server-diagnostics` | Private live/recent runtime logs, health, exit status and build correlation |
| GET | `/api/publisher/apps/APP/diagnostic-events` | Read this game’s recent [browser and server events](server-diagnostics.md#browser-and-game-timeline) |
| POST | `/api/publisher/apps/APP/builds/BUILD/publish` | Validate and promote; optional `{"listed":false}` for admin-only preview. The first publish of a new game can return 409 `duplicate_title`. A missing required SDK target returns 422. Otherwise dropping or lowering an active target returns 409 unless [explicitly confirmed](publishing-http.md#sdk-rollback). Dropping multiplayer or a game server that the current live build has still publishes, and the response `warnings` include `drops_live_hosting`. |
| DELETE | `/api/publisher/apps/APP/builds/BUILD` | Remove an unused build |
| DELETE | `/api/publisher/apps/APP` | Unpublish and expire sessions; retain builds/saves |

The capabilities `architecture` field describes the **server**, not the agent
machine. Choose a CLI download using the machine running the publishing tool.

Create body: `{"manifest":MANIFEST,"server":null,"spa":false,"cross_origin_isolation":false}`.
When `server_packaging.enabled` is advertised, `server_recipe` can replace the
advanced `server` image object. See [managed packaging](server-packaging.md) and
the [Node agent recipe](engines/node-server.md). These two server inputs are mutually
exclusive. Server source never enters the public web export. Finalize packaging
after uploading both client and server files; publish only when its state is `ready`.
Claim is the exception to bearer authentication: send `{"token":"HEX_SECRET","app_id":"APP"}`,
stripping the `infuser_setup_` prefix from the copyable code. Success returns the
connection file. A failure keeps `error` as text and adds `code`: `invalid` or `already_used` (both 401), or `expired` (410). A replacement
code invalidates previous unclaimed codes for that app. Never print either secret.

Tags use `{"tags":["puzzle","3d"]}`. Choose up to eight lowercase IDs, 1–32 letters,
numbers or dashes, without leading/trailing dashes. Prefer the catalog; custom
tags are allowed. Manifest `tags` initializes the game's tags at first publication;
later builds preserve author edits. Use the tags endpoint to change them explicitly.

See [readable game URLs](game-urls.md) for authenticated resolution and naming.
Publishing responses include the canonical `slug` and `url`.

The manifest follows `examples/game-manifest.json`. IDs are lowercase slug strings,
up to 48 characters, beginning with a letter. Upload the engine's UTF-8
`index.html` as exported. When a browser loads that page inside the player,
Infuser adds `<script type="module" src="/_infuser/sdk/v1.js"></script>` for SDK
major 1, or `/_infuser/sdk.js` otherwise, before the first element. A script
that already has that exact `src`, `type="module"`, and no `nomodule` is left
as it is. A classic script tag does not count. The player cannot be framed, and
it sets `window.infuserHosted`. The game reads that flag from `window.top`.
Opening the game host itself as a top-level page does not add the script. An
`index.html` over 4 MiB, or a UTF-16 page, is not injected. The current helpers
still work: they read `window.top` and import the SDK themselves. Only an older
build whose bundled helper looks for the script tag needs
`<script type="module" src=...>`. Do not load two SDK URLs in one page,
such as the legacy file and v1, or the same file with a query string. That is
unsupported: the second copy's exports are not a second session. The upload
response is the path and size. It does not warn when the tag is absent, and
publish does not require the tag.
Files are limited to 128 MiB, builds to 512 MiB and 8,192 files, and each app to 12 builds.
A valid create at that cap retires the app's oldest build that storage cleanup would already
remove, ignoring only the draft-age and grace clocks, in report mode and delete mode.
The live build and its predecessor stay, along with betas, queued or in-progress server
builds, and builds that are in use or have a live launch. If nothing can be retired the
response is 413; remove one with `DELETE /api/publisher/apps/APP/builds/BUILD`.
An upload that sends no bytes for 240 seconds is closed. After those 240 seconds the
server also closes it when the elapsed time is longer than the budget for the bytes
received so far: the longer of 240 seconds and the time to send those bytes at 32,000
bytes per second (256 kbit/s), plus 120 seconds. That rule is the same with or without
Content-Length, so declaring a large length and trickling bytes cannot hold an upload
slot for the maximum-file budget. Content-Length only caps the deadline at that budget
for `min(Content-Length, the per-file maximum)`. A declared length above the maximum
(128 MiB for a web file, 16 MiB for server source) is rejected before an upload slot
is taken. A 79 MB file sent at that minimum rate is allowed about 43 minutes. The
publisher CLI sends Content-Length and sets each file's request timeout to the budget
for the file's real size, so the client and the server agree. The separate publish
request still waits 240 seconds, which covers server compression of files up to 64 MiB.
Larger files, and an uploaded `.br` or `.gz`, are not compressed again on that request.
The installation also has an aggregate content budget and a free-disk reserve.
Drafts can be resumed by checking the file inventory. Published files are immutable.
No arbitrary remote URLs are fetched and no build scripts execute on the host.

Optional card art uses the ordinary file upload at `infuser-art/card-hero.webp`.
`capabilities.card_art` advertises `path`, `width`, `height`, `max_bytes`,
`format`, and `derivatives` (the smaller widths a cover URL can serve). See the [card art guide](card-art-guide.md) for the image constraints;
invalid images return 422. Bundled art belongs to the immutable build and activates
with it. For artwork, title, or description changes, use the [metadata API](game-metadata.md),
advertised by `capabilities.game_metadata.version = 1`. The metadata response
includes the active build’s `orientation`. Declare `portrait` or `landscape`
in the build manifest when `game_metadata.orientations` is advertised.
Omitting it selects landscape. A raw WebP PUT to the
app-level `card-art` endpoint applies immediately without touching builds or
sessions. DELETE clears that override. Metadata PATCH accepts `{"title":"Name"}`
or `{"title":null}` to restore the build title. After an admin renames the game,
`title_locked` is true and a different title, or `title:null`, returns 409. Sending
the locked title again changes nothing. Omit `title` to edit the description or
art prompt. The next publish keeps the locked Library name and does not copy the
manifest title over it. Description accepts
(1–2000 plain-text characters) or `description:null` when capabilities include
`game_metadata.description_max_chars`. Read existing metadata before editing.
`art_prompt` (up to 4000 characters, or null to cancel) stores a private pending
art request when `game_metadata.art_prompt_max_chars` is advertised. Prompts are
not included in player responses. Optional model authorship fields —
`author_models` (up to 10 distinct names, each 1–120 characters; the patch
replaces the whole list, so an update reads the existing list and adds the
models it used), `author_model` (one name, which replaces that list; do not
send both in one patch), `effort_level` (1–40 characters), and cumulative
`estimated_prompts` (integer `1`–`1000000`), each nullable to clear — are
accepted when `game_metadata` advertises them and shown on the Library game
detail popup. `engine` is one ID from `game_metadata.engines` (`bevy`, `godot`,
`unity`, `threejs`, `html`, `other`): the engine family, not a version or the
publishing path, and separate from `supported_engines`. Omit any field you do
not reliably know rather than guessing, including the model name. Descriptions,
model authorship, engine, prompts, and overrides survive later publications;
none requires a manifest field. The all-games metadata list advertises the same
`author_models` limits and `engines`, and each game includes `author_models`,
`author_model`, and `engine`.

Publishing keys inherit their creator’s [private group](private-groups.md).
Manifests cannot choose or change a group.

An operator can provision a [group or all-games metadata key](clubhouse-operations.md#art-agent-keys). It can list
`GET /api/metadata/apps`, read/PATCH `/api/metadata/apps/APP`, and PUT/DELETE
`/api/metadata/apps/APP/card-art` across games within the key’s scope. It cannot publish builds, access
saves, or administer members. Ordinary game keys cannot enumerate other games.

An optional advanced `server` object uses the validated game settings documented
in `deploy/infuser.example.toml`. Images must already be staged on the host and
pinned to a digest; image upload/build/pull automation is not yet provided.
For `web:true`, the player endpoint is its game origin plus `/_infuser/server`;
The platform authenticates and strips this prefix before proxying HTTP/WebSockets. Native
TCP/UDP endpoints use expiring IP admission plus game-validated launch tickets.
The first publish of an app that has never had a ready build compares the manifest
title with current Library names in the same private group, including hidden games
and an admin's locked name. Comparison trims leading and trailing whitespace and
ignores case. Internal spaces, punctuation, and accents are not folded, so
`Pond` matches ` pond ` and `POND`, while `Pond Life` does not match `Pond  Life`
or `Pond-Life`. A match returns 409:

```json
{"error":"A game with this title already exists: \"Pond\" (id pond, address pond, hidden). ...","code":"duplicate_title","matches":[{"app_id":"pond","title":"Pond","slug":"pond","hidden":true}]}
```

`matches` names each existing game's title, id, slug when it has one, and whether
it is hidden. Publish an update to that game instead. The build draft is kept, so
the same publish can be retried with `{"allow_duplicate_title":true}` when a
separate copy is intentional. The CLI flag is `--allow-duplicate-title`. An update
to an app that already has a published or ready build never returns this warning,
even when the new manifest title matches another game. Capabilities advertise
`game_metadata.duplicate_titles.version`.

Publishing returns 202 with `state:"queued"` while the game has an active managed
server or peer room. The upload activates after that server shuts down or the
peer session ends;
the current client/server pair remains available until then. Build inspection
returns `publication_state` (`uploading`, `queued`, `published`, or `retained`).
A newer publication request replaces the pending one. Pending builds cannot be
changed or deleted; unpublishing the app also cancels its pending update. The queue
survives controller restarts. Never force a second server or give players mismatched
clients. An admin force-restart UI is not implemented yet.

For peer-hosted games, `sdk.capabilities` includes `peers.rooms.v1` when
independent rooms are available. The legacy `session_policy: "one_per_app"`
field describes the managed server process. Room capacity and admission are
per gameplay session. See [peer rooms](peer-hosting.md).

### Reuse unchanged files

When capabilities advertise `file_reuse.version` equal to `1`, a publisher can
POST to the draft's `/reuse` route before uploading files. With any other version
or no advertisement, use ordinary file PUTs for the whole export.

```json
{"files":[{"path":"assets/level.txt","bytes":3,"sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}]}
```

Send 1–128 distinct relative paths per request (96 KiB JSON maximum). Use
the exact byte count and lowercase SHA-256 of each file. The example hashes
the three bytes `abc`. Each request and the completed draft must fit the
ordinary build limits. Include uploaded compressed variants and native
archives individually. Private server source still requires separate PUTs.

Infuser checks the publisher's current unpublished beta first, then the game's
live build. A successful response such as `{"reused":["assets/level.txt"]}`
lists only files already copied and verified in the draft. PUT every omitted
file. Each build uses its own storage and counts in full against quotas.

Send one batch at a time per game. The CLI retries busy responses, then
stops on any remaining error or invalid reply without falling back to a full
upload. A failed batch may leave files in the draft. Repeating it safely
replaces matching files.

Keep the export stable until publication completes. Just before publishing,
the CLI checks reused files for changes in size or modification time.

| Status | Meaning |
|---|---|
| 400 | Malformed JSON, invalid ID, path, digest or batch size, or repeated path |
| 401 | Missing or invalid credential for this game |
| 403 | Disabled membership or group mismatch |
| 404 | Unknown draft |
| 408 | File staging timed out |
| 409 | Published build or sealed inputs |
| 413 | Request body, file size, file count or build size exceeds a limit |
| 415 | Expected JSON content type |
| 422 | Invalid request fields or cover art |
| 500 | Internal error, including unexpected file I/O failures |
| 503 | Publishing is busy or under maintenance. Follow `Retry-After` |
| 507 | Insufficient disk reserve or installation content budget |

### Target receipt

GET `/api/publisher/apps/APP/builds/BUILD` returns `manifest.sdk` and, for
targeted builds, a separate `sdk_contract` receipt. Check `target`, `major`
and `api_major` (all 1 for SDK 1.0), the sorted `features` names and
`sha256`. The digest covers the validated SDK declaration including defaults,
serialized as compact UTF-8 JSON with object keys sorted recursively and array
order preserved. An omitted `required_capabilities` becomes `[]`. Empty
`features` are omitted. The CLI performs this comparison before promotion.

## Player website

These routes require an authenticated [member profile](profiles.md).
Requests that change data also require the exact website HTTPS Origin.
A publisher credential cannot be used as a player login.

- `GET /api/me`, `GET /api/library` — identity, games, friends, reactions.
- Admins can select **Emoji reactions only (no chat or voice)** on an invitation or in Admin tools → Members. This applies to the member’s profile in that Library and follows the profile on visits. Sign-in and game publishing still work. The Library returns reaction emojis with empty notes and no shared screenshots. Chat, chat notifications and voice are unavailable. Clearing the setting restores access.
- `PUT /api/admin/members/communication` accepts `{"email":"<member handle or email>","limited_communication":true}`. Both the member list and the member’s own Library and identity responses include `limited_communication`.
  Library games include `author: {id, name, avatar}` from the existing owner/member records,
  or `null` for an unrecorded owner. `id` is the same opaque player ID used for
  presence; no email is exposed. `avatar` is a curated picture ID or `null` for
  initials. Friends and `/api/me` include the same optional `avatar` field.
  Each game's `players` entries include `{id, player_id, name, avatar, guest}` for allowed,
  enabled sessions seen within the last 90 seconds. Card badges show these active
  sessions, combining duplicate signed-in sessions and labeling guests separately.
  `player_id` matches `join_targets[].player_id`, including each guest’s distinct
  session identity; `id` remains the profile ID used for the portrait.
  `/api/me` also returns `avatars: [{id, name}]`, the available picture catalog,
  and `appearance`, the profile's saved look (`null` until saved, or
  `{"theme":"nightglass","schemes":{"nightglass":"amber-hearth"},"custom":{"nightglass":{"primary":"#122128","accent":"#b5ead6","secondary":"#e8d5a4"}}}`).
  `GET /api/profiles` includes each profile's `appearance` as well so the
  profile chooser can pre-cache the selected profile's theme before navigation.
  Its mixed display order is stable across sessions; new pictures slot in without
  changing existing pictures' relative order. Clients should preserve this order.
  Library games include `description` (nullable plain text) and `card_art_url`
  (null for the fallback). Use the returned cover URL as-is. An override URL's
  last segment is the content hash. A build cover's URL adds that file's content
  hash after the build id, because a deleted build id can be reused. Those
  content-addressed URLs are `private, max-age=31536000, immutable`. A legacy
  build URL without the hash still works and keeps revalidating. `?w=384`,
  `?w=640`, or `?w=768` returns a smaller WebP of the same image; any other `w`
  is 400. The stored master stays 1024 and is not rewritten. Images require
  membership. Hidden images require admin membership; inactive or replaced image
  URLs return 404.
- `GET /api/profile` — returns `{"users":[{"name":"Alex","avatar":"circuit-fox"}]}`
  for profile-picker usage badges. Requires active membership; includes enabled
  accounts in the current group, including offline accounts, with a selected
  picture. Initials-only accounts are omitted. Operator inspection uses the
  inspected group. No emails or account permissions are exposed. The picker
  refreshes this information when opened; shared pictures remain selectable.
- `PUT /api/profile` with `{"avatar":"circuit-fox"}` — saves the signed-in member's
  picture; `{"avatar":""}` restores initials. Returns `{"avatar":ID_OR_NULL}`.
  Unknown IDs return 400; missing/null values and extra fields are rejected.
  Authentication, active membership, and the exact HTTPS Origin are required.
  There is no target-user field, file upload, or remote image URL.
  `GET /assets/avatars/ID/128.webp` and `256.webp` serve embedded public artwork.
  Member updates preserve the selection; accounts without one show initials.
- `GET /api/profile/appearance` — returns `{"appearance": ...}` (`null` if unset)
  for the active profile (selected via `X-Infuser-Profile` when the account holds
  multiple profiles).
- `PUT /api/profile/appearance` with `{"theme":"nightglass","schemes":{},"custom":{}}` —
  saves the active profile's theme, optional Nightglass color scheme, and optional
  custom `#RRGGBB` colors (`primary`, `accent`, `secondary`). Unknown theme IDs,
  unknown scheme IDs, themes that do not support schemes or custom colors, invalid
  hex colors, and unknown JSON fields return 400. Authentication, active
  membership, and the exact HTTPS Origin are required; read-only operator
  inspection returns 403. Saved rows are isolated per profile and removed if the
  profile is deleted.
- `POST /api/my-games` with `{}` — reserves a publishing connection for an existing
  project without asking the user for a name. Returns `app_id`, `api_url`,
  `setup_code`, `expires_at` (Unix seconds), `supported_engines`, and `tag_catalog`;
  no permanent credential. The agent supplies the real title at publication,
  which assigns the readable URL. Optional `title` retains the older workflow.
- `POST /api/my-games/APP/setup` — owner/admin replaces an unclaimed setup code.
- `PUT /api/apps/APP/tags` — owner/admin sets `{"tags":["chill","puzzle"]}`.
- `POST /api/apps/APP/launch` with `{"guest":false}` — scoped launch URL; game owns
  mode selection. Legacy explicit `mode` is still accepted. Managed builds with
  `manifest.server_start:"on_demand"` start at their title screen without a server;
  builds without that declaration retain launch-time warming.
  Opted-in peer and dedicated games also accept an optional [Join friend intent](launch-intents.md).
- `GET /api/launches/ID` — owner-only startup polling/renewal.
- `PUT /api/apps/APP/reaction` with `{"emoji":"🚀","text":"Loved it!"}`; DELETE to remove your own.
- `DELETE /api/admin/apps/APP/reactions/PLAYER` removes a reaction and its note.
  Requires an admin in their home view, with same-origin protection. `PLAYER` is
  the opaque reaction author ID from the Library. Library games expose
  `can_moderate_reactions`; the website offers deletion through each reaction’s
  **⋯** menu in game details. Moderation affects only the current group’s deployment,
  including borrowed games; it never deletes the source group’s reactions.
- Admin-only `PUT /api/admin/apps/APP/visibility` with `{"listed":true}` or
  `{"listed":false}` changes the active game's visibility without publishing a build.
  Requires the exact HTTPS Origin. In the full game popup's **Admin actions** (⋯)
  dropdown, choose **Hide game** or **Unhide game**. Hidden games remain available to admins but are omitted
  from player Libraries and reject new player launches. Existing sessions continue.
  Admin hides persist through pending/future build publications, even when the publisher
  requests `listed:true`. Metadata and build updates remain available through the API.
  **Unhide game** clears the admin hide and shows the latest active build.
  Library games expose `can_manage_visibility` only for admins managing their own group's games.
- Admin-only `PUT /api/admin/apps/APP/title` with `{"title":"Night Pond"}` changes the
  Library name and locks it. The name is trimmed, 1–80 characters, without control
  characters. The slug, app id, saves, and play address stay the same. A later
  agent publish keeps this name. The response includes `title_locked:true` and
  `slug_unchanged:true`. In **Admin tools → Games**, choose **Rename**.
- Admin-only `GET /api/admin/apps/APP/deletion` describes what deletion removes:
  releases and web files, saves (including any scores), screenshots, reactions, cloud checkpoints,
  publishing connections, publish captures, dedicated-server containers, world
  volumes, packaged images, and the address. Operator-supplied images that Infuser
  did not build are left on the host. `blocked` explains when delete will refuse.
- Admin-only `POST /api/admin/apps/APP/deletion` with `{"confirm":"Night Pond"}`
  deletes a hidden game after the admin types its current name, ignoring spaces
  at the ends. A visible game returns 409. A live room, a running dedicated server,
  or a publish still in progress also returns 409; delete does not stop them.
  The record lists who deleted which game and when in `admin-audit.jsonl` in the
  state directory. In **Admin tools → Games**, **Delete** is available only for a
  hidden game and shows the removal list before the name is typed.
- `GET /api/admin/games` lists the signed-in admin's published games with `id`,
  `title`, `slug`, `hidden`, and `title_locked`. In **Admin tools → Games**,
  **Gift** offers a published game to every other group, and **Withdraw** takes
  that gift back. The button is hidden when gifts are not enabled. Other groups
  are not named on this screen. Gift routes are documented with
  [private groups](private-groups.md#gifts).
- Admin-only `/api/admin/members` GET/POST and `/api/admin/credentials` GET/POST;
  DELETE `/api/admin/credentials/ID` revokes a credential.
- Admin-only `PUT /api/admin/members/handle` with `{"email":"player@example.com","name":"New handle"}`
  renames an existing member. Requires the exact HTTPS Origin. Handles are trimmed,
  1–40 characters, without control characters. Returns `{player_id, name}`; preserves
  identity, permissions, enabled status, avatar, and saves. Unknown members return 404.
  Ordinary players cannot rename themselves or anyone else; `/api/profile` accepts
  avatar selection only. The admin opens their profile picture menu, then **Admin tools → Members → Rename**.

## Game SDK and saves

The launch URL contains a short-lived, single-use token in its fragment. A minimal
bootstrap exchanges it for a secure, HttpOnly, host-only game cookie and removes
the fragment before loading any game code. Portal Google cookies never go to
untrusted game hosts. Normal player/app/build hosts are stable; every guest launch
gets a fresh host. A new build gets a different origin so it cannot replace the
cookie or assets in an already-open old build. Cloud saves persist across builds.
Ordinary `localStorage` and IndexedDB do not: each build is a new origin.
Small device preferences use [device settings](#device-settings) instead of saves.

For new integrations the browser SDK is `/_infuser/sdk/v1.js`; legacy builds
retain `/_infuser/sdk.js`.
The [game API reference](sdk/api.md) covers the module exports and
`window.Infuser`. See [Web startup](sdk/getting-started.md#connect-a-web-game)
for a first integration.
Launches open `/_infuser/play`, with fullscreen and return-to-Library controls in a
slim title bar above a same-origin game frame. The game still loads at `/` with its
own viewport, so fixed canvases and root-relative assets work without rewriting.
The SDK maintains the game session; it adds no controls over the game content.

For opt-in managed backends, [runtime sessions](runtime-sessions.md) add
`runtime.acquire()`, `runtime.status()`, and `runtime.release(sessionId)`:
`GET/POST /_infuser/api/v1/runtime/v1` and `DELETE /_infuser/api/v1/runtime/v1/SESSION_ID`.
These endpoints do not select a gameplay mode, create parallel servers, or end
the browser/cloud-save session. Peer-hosted games use the separate peer API.

[Dedicated sessions](dedicated-sessions.md) use `sessions.connect()` and
`sessions.disconnect()` for verified WebSocket admission, exact joins and
reconnects. The protocol supports Node and static executables, with reference
adapters in JavaScript and Rust. Opt in to `sessions.v1` and
`connections.websocket.v1`. With [cross-launch recovery](dedicated-sessions.md#resume-from-a-new-browser-or-device)
enabled, `sessions.resumable()` lists held seats for the signed-in player and
`sessions.connect({action:'recover', claim})` reclaims a selected seat.

`presence.get()` reads `GET /_infuser/api/v1/presence/v1` without acquiring anything.
It separates online members, launches with this game open, and active peer-room
participants. Peer hosts use `PUT /_infuser/api/v1/peers/PEER/joinability` with
`{ "epoch": "SESSION_ID", "joinable": true }`. A targeted join sends
`expected_epoch` to `POST /_infuser/api/v1/peers`. To host a fresh room, send
`create: true` and a new `connection_id`. Admission starts open unless the host
supplies `joinable: false`.
See the [presence contract](presence.md) for admission, expiry and compatibility.

`launchIntent.consume()` uses `POST /_infuser/api/v1/launch-intent/v1/consume`. It returns
the launch's intent at most once; ordinary launches and repeated reads return
`{"intent":null}`. The game handles it after loading and retains a title-screen
fallback. Targeted peer joins can supply both `expected_epoch` and `expected_player`.

- `GET /_infuser/api/v1/context` — player identity, guest flag, app/build, scoped game
  ticket and ready endpoint. Never treat a display name as an identity.
- `POST /_infuser/api/v1/heartbeat` renews the launch at startup and every 25 seconds.
  SDK v1 also sends one when the game becomes visible again. The five-minute
  liveness deadline controls whether the launch counts as open. Member, guest, native and visit launches can resume
  until seven days after their last heartbeat or initial exchange. Membership and
  visit access are checked on each request. Pressing Play creates a launch.
  Earlier launches keep their own heartbeat and expiry deadlines on every device.
  A save already sent with the previous cookie can finish normally.
  Signing out ends personal web launches started from that browser’s Library
  session for the selected profile. Launches on other devices, sibling profiles,
  guests, visits, native games and launches created before session tracking keep
  their own authorization. Disabling membership still revokes access everywhere.
- If the backend stops, the heartbeat reports HTTP 200 with state `"ended"`.
  After the dead lease is cleared, runtime status reads `"idle"`. Offer to
  reconnect or choose a mode. The launch can still save. The player handles
  `update_available` (a game build update) and `client_update` (Infuser web
  client version and emergency reload generation).
- When launch authorization ends, the controller sends the `Infuser-Session: ended`
  header and the `session_ended` error code. SDK v1 stops the heartbeat and signals
  `infuser-session-error` once. The error includes a machine-readable `reason`
  and a player-facing `message`. The player shows the explanation and a Library
  link. If the launch record has already been cleaned up, Infuser can only say
  that it no longer recognizes the session. Visit heartbeats use the same marker.
  An expired room, disconnected server or save conflict leaves the game session usable.
- `DELETE /_infuser/api/v1/heartbeat` stops announcing play. All launch kinds
  retain authorization under the same seven-day rule.
- `GET /_infuser/api/v1/saves/SLOT` — `{version:0,data:null}` for an empty slot.
- `PUT /_infuser/api/v1/saves/SLOT` — `{version:EXPECTED,data:JSON}`; returns new version.
  A stale version is 409. Limit 1 MiB/slot, 16 slots/player/game. Add your game's
  schema version inside data. Guest saves expire with the session; personal saves
  survive releases and daemon restarts. Publisher credentials cannot access them.

For native sockets, servers receive `INFUSER_SERVER_TOKEN` and `INFUSER_API_URL`
as runtime environment variables. Verify the client's scoped ticket by POSTing
`{"ticket":"..."}` to `/api/server/verify` with that **server** bearer credential.
The response is game-bound identity and expiry. Authenticate joins, periodically
revalidate, and never accept a publisher token or client-claimed identity.

### Other tabs and saving before leaving

In browser SDK v1, `Infuser.tabs.others` is the number of other open SDK v1 game
pages on this game origin. Listen on `window` for `infuser-tabs`. Its
`event.detail` contains `{others, unsaved}`, where `unsaved` describes **this
tab**. The player shows the notice automatically. Games can start immediately.

Call `Infuser.saves.setDirty(true)` when progress changes. Clear it with
`setDirty(false)` after the save is acknowledged, provided the player hasn’t
made further edits. The default is false. Dismissing the notice has no effect
on saves.

Register your existing autosave routine once:

```js
const unsubscribe = Infuser.onBeforeLeave(reason => {
  if (hasUnsavedChanges()) savePendingProgress();
});
```

The callback runs when the document becomes hidden (`"hidden"`) and when the
page exits (`"pagehide"`). Both can happen for one departure. Have the routine
reuse any in-flight save, keep a local draft of pending edits, and handle a
failed write. Call `unsubscribe()` if you remove the game’s save handlers.
Browsers can terminate a tab before a callback runs or a network save finishes.
Save at checkpoints during play as well.

Each new tab discovers live peers directly. An abrupt close can leave an old
count in a surviving tab until another tab opens. Other browsers, devices,
and separate game origins (including different builds and fresh guest
launches) are outside the count.

Keep the version returned by `saves.load()` or the last acknowledged
`saves.save()`. If two copies save against the same version, one succeeds and
the other receives HTTP 409. Keep the local edits, load the current save and
let the player choose what to keep. The same check protects writes across
browsers and devices. For games that need Infuser to retain both candidates,
see [cloud checkpoint conflicts](cloud-save-design.md#revisions-conflicts-and-retries).

### Device settings

`device_settings.v1` is optional. Use it for a few small preferences that belong
to this browser, such as graphics quality, volume, and developer switches.
Progress still goes through saves or cloud checkpoints. Check
`capabilities.sdk` on `Infuser.ready` (and `device_settings` on
`GET /api/publisher/capabilities`) before calling it. The limits are
`capabilities.device_settings`: version 1 allows **32** keys, names of at most
**64** characters, and **8192** bytes of JSON for one game and player.
`Infuser.device.limits` repeats those numbers.

```js
const session = await Infuser.ready;
const graphics = await Infuser.device.get('graphics'); // null when unset
const {persisted} = await Infuser.device.set('graphics', 'medium');
await Infuser.device.remove('graphics');
const settings = await Infuser.device.all();
const kept = await Infuser.device.persisted();
```

`get` resolves to the JSON value or `null`. `all` resolves to a plain object.
`set` and `remove` resolve to `{persisted}`. Values are JSON: objects, arrays,
strings, finite numbers, booleans, and `null`. `undefined`, functions, and
`NaN` reject. Names are non-empty text without control characters. Reserved
names are `__proto__`, `constructor`, `prototype`, and anything starting with
`infuser.`. A write that would pass 32 keys or 8192 bytes rejects with
`DeviceSettingsError` (`code` `device_quota`, `device_key`, or `device_value`)
and leaves the stored values unchanged.

Beta and live share this bag. Version the key (`graphics.v2`) or put a schema
version in the value. A build that does not understand the value must leave it
in place. Two tabs share the bag. Each write reads it again first, and the
write that finishes last replaces the bag: concurrent writes are
last-writer-wins.

Apply defaults first. Do not block game startup on `Infuser.device` for more
than about a second. The player shows the game after at most 800 ms even when
the Library page is still loading, then on legacy builds applies a saved HD/MAX choice when
that page answers. A relay that never answers leaves the calls on page memory
(`persisted: false`) instead of hanging. A relay that answers after that
takes over, and keys written in the meantime are copied onto it.

Nothing is sent to the server. The player asks a hidden Library-origin page to
keep one entry for this app and this profile. A new build, a Join friend
launch, and a visit all use that entry, so the settings survive those fresh
origins. Beta play uses the same entry as the live game. `persisted: true`
means the Library page wrote them. `persisted: false` means the browser blocked
that storage (partitioned iframes can do this). The calls still resolve, using
memory for the current page, and a reload starts empty. Outside the Infuser
player, including a local trunk build, the calls do the same.

Guests share one settings bag for that game in this browser. It is not a
profile, it is not the owner's settings, and it is not synced. It lasts across
guest launches when the browser gives the Library iframe the Library's own
storage. A browser that partitions storage by the top-level site gives each
guest launch an empty bag, because every guest launch is a new origin.
Signed-in players are unaffected. Join friend and visits keep the
signed-in profile's own bag. `/device-settings` and its scripts are not behind
the Library sign-in gate (`session_auth` only gates `/api/*`), so a guest
iframe can load them without a Library session. The chat preview is separate:
guests do not get that frame because its API requires a signed-in profile.

These are preferences, not secrets and not saves. On legacy builds the HD/MAX
button uses the same Library page. That choice does not count against the 8192
bytes. A choice the previous player bar saved on this build is copied across
once. Game-managed builds ignore it without disabling the game's device settings.

## Current boundaries

Peer-hosted WebRTC signaling and TURN are available when configured; relay
fallback is mandatory. The [PeerJS adapter](peerjs.md) additionally requires the
`peers.peerjs.v1` capability and shared PeerServer service.
The [native Godot preview](engines/godot-native.md) adds verified client delivery
through the desktop companion. It currently accepts client-only single-player
games on Windows/Linux x86-64; native multiplayer is not supported.

Native pairing uses `/api/native/v1/device/start`, explicit signed-in
`/api/native/v1/device/approve`, and verifier-protected `/api/native/v1/device/token`.
Signed-in `POST /api/native/v1/play/APP` accepts `platform` and `guest`, returning
a one-use `infuser://` launch link. The companion claims it at
`POST /api/native/v1/claim` using its profile-bound device credential. Devices can
be listed/revoked under `/api/native/v1/devices`; an app can revoke its own key at
`POST /api/native/v1/device/revoke`. Game agents should use `infuser publish` and
the engine adapter rather than implementing this companion protocol themselves.

Managed Node source packaging has a bounded, durable build queue when enabled.
Other engine recipes and multi-branch previews remain out of scope.
An admin-only preview is an app visibility setting; it does not
create a second server. Guest browser/native directories and cloud saves are
isolated; server games must honor the returned guest identity.
