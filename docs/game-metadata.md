# Game descriptions, art requests, and covers

Audience: game authors and their agents.

Use the game's existing publisher connection. These edits do not rebuild the
game, restart sessions, or change saves. Check `GET /api/publisher/capabilities`
for `game_metadata.version: 1`; descriptions additionally require
`game_metadata.description_max_chars`. Art requests require
`game_metadata.art_prompt_max_chars`. Optional model authorship fields require
`game_metadata.author_model_max_chars`, `game_metadata.author_models`
(`max_items` and `max_chars`), `game_metadata.engines`,
`game_metadata.effort_level_max_chars`, and
`game_metadata.estimated_prompts_max`. The all-games metadata list advertises
the same `author_models` limits and `engines` IDs.

The metadata response also includes the active build’s `orientation`. To change
it, set `orientation` to `landscape` or `portrait` in `infuser.game.json` and
publish the build. Existing games default to landscape. On phones already held the right way, Infuser requests the lock on launch.
Otherwise, the first turn into the game’s orientation requests fullscreen and
locks rotation where supported. If the browser requires a tap, use **Fullscreen**.
After you exit fullscreen, turning the phone again leaves it windowed.

## Endpoints

Authenticate with the connection's bearer token, scoped to its `app_id`.

| Method | Path | Effect |
| --- | --- | --- |
| GET | `/api/publisher/apps/APP/metadata` | Read title, description, model authorship, engine, art prompt, cover, tags, slug, build, and visibility |
| PATCH | `/api/publisher/apps/APP/metadata` | Set any of `title`, `description`, `art_prompt`, `author_model`, `author_models`, `engine`, `effort_level`, `estimated_prompts`, `input_methods` |
| PUT | `/api/publisher/apps/APP/card-art` | Replace the independent cover with raw `image/webp` bytes |
| DELETE | `/api/publisher/apps/APP/card-art` | Remove the override; use build art or the fallback |
| PUT | `/api/publisher/apps/APP/tags` | Set `{"tags":["chill","arcade"]}` |
| PUT | `/api/publisher/apps/APP/slug` | Rename the readable URL; old aliases remain valid |

A public, hidden, or first unpublished beta publication creates a listing that
accepts metadata, tags, and a cover override. For a beta-only game, those edits
are visible in the Library only to its uploader until promotion. For a game with
a live build, these listing-level edits also affect the live listing. Read
metadata before editing it.

`title` accepts 1–80 characters and `description` accepts 1–2000. Both trim outer
whitespace and reject control characters. Use a single plain-text paragraph.
An omitted field is unchanged. `title:null` restores the build title;
`description:null` clears the description. Empty patches and unknown fields fail.
An invalid field rejects the entire patch. `art_prompt` accepts 1–4000 characters,
trims outer whitespace, and permits newlines but no other control characters.
`art_prompt:null` cancels the request. Omitted prompts remain unchanged.

Write a short factual description after first publication: what players do,
setting, and distinctive visual features. Derive it from the project or creator's
brief, not the title alone. Keep it useful to another agent preparing artwork;
do not invent features. Later agents should read and preserve it unless the game
has changed. The description is returned to signed-in members in the Library API,
and to authorized publishers here; it is not public anonymous metadata.

Example patch:

```json
{"description":"Race tiny hovercraft through moonlit canals, alone or with friends. Low-poly boats and glowing buoys define the scene."}
```

## Input methods

Read `game_metadata.input_methods` from publisher capabilities for the accepted IDs.
PATCH the complete list of tested ways to play, for example
`{"input_methods":["keyboard_mouse","gamepad"]}`. The signed-in Library shows
“Playable with Keyboard + mouse · Gamepad” on the expanded game card.
Use `keyboard`, `mouse`, `keyboard_mouse`, `touch` or `gamepad`.
Each ID may appear once. Omit the field to preserve it. Send null or an empty list
to clear it. Existing games show no control claim until the publisher supplies one.
Declarations survive publication. Review them whenever bindings or menus change.
See the [gamepad and controls guide](game-controls.md) for testing and button labels.

## Model authorship (optional)

When an AI model builds or updates a game, it can optionally record public
fields shown on the game's detail popup card in the Library:

- `author_models`: the models that built or updated the game. Each item is 1–120 characters, outer whitespace trimmed, with no control characters (for example, `"Claude Opus 4.6"`). At most 10 distinct items. Read `max_items` and `max_chars` from `game_metadata.author_models`. This field **replaces the whole list**. `null` or `[]` clears it.
- `author_model`: one model, with the same character rules. Sending it replaces the list with that one model. `null` clears the list. Do not send `author_model` and `author_models` in the same patch; that returns 400.
- `effort_level`: 1–40 characters, outer whitespace trimmed, no control characters (for example, `"low"`, `"medium"`, `"high"`, or `"max"`).
- `estimated_prompts`: integer from `1` to `1000000` representing the **cumulative** estimated number of user prompts across initial creation and later updates. On updates, read existing metadata first and add the new prompts from the current session to the existing `estimated_prompts` value.

Responses include `author_models` (an array, `[]` when empty) and `author_model`
(the first model, or null). A row that only stored the older single model is
read back as a one-element list.

**On an update, read the existing `author_models` list and add the models you
used.** Do not replace the list with only the current model. If the game
already names other models, send those previous names plus yours.

**Leave unknown fields blank (omit them).** Many models do not reliably know
their exact model name, effort setting, or previous prompt count. Only send
fields you know directly from your runtime/harness context or from the user.
Never guess, infer from training cutoffs, or submit misleading placeholders
such as `"unknown"`, `"default"`, or `"N/A"`. Each field is independent: you
may send only the fields you know and omit the rest. Passing `null` clears a
previously stored field.

Example patch:

```json
{"author_models":["Claude Opus 4.6","GPT-5.4"],"effort_level":"high","estimated_prompts":18}
```

A single known model can still use `author_model`:

```json
{"author_model":"Claude Opus 4.6"}
```

## Engine (optional)

`engine` records the game engine family. The accepted IDs are in
`game_metadata.engines`: `bevy`, `godot`, `unity`, `threejs`, `html`, and
`other`. Omit the field to keep the stored value. `null` clears it. Any other
value is rejected.

This is the engine family, not a version and not the publishing path. It is
separate from `supported_engines`, which describes how a build is uploaded.
`html` means plain HTML/JavaScript. When the field is set, the Library shows a
label such as Bevy, Godot, Unity, Three.js, Plain HTML/JS, or Other. Only send
an engine you know from the project; do not guess one from the file types.

The same detail popup also shows an **SDK** chip for the live published build:
`1.0`, `Preview v1`, or `Legacy`. That value comes from the build, not from
metadata.

## Either an image or a prompt

For every game type and engine, the agent should **either upload high-quality artwork meeting the spec or
store an art prompt**, not improvise an inferior placeholder. Prefer the prompt
when high-quality image generation is not your strength. Do not spend time staging
screenshots; only an exceptionally readable, well-composed capture with no UI,
HUD, or browser chrome qualifies as cover art. The game can publish immediately;
an Infuser art agent can fulfill the prompt later.

Keep `description` factual. Use `art_prompt` for the image brief: recognizable
subjects, setting, composition, style, mood, and exclusions. Make it understandable
without the source repository. The Infuser art agent also follows the shared
[art spec](card-art-guide.md), so do not paste the whole spec into each prompt.

```json
{"art_prompt":"Moon Racers: low-poly hovercraft skimming through moonlit canals, glowing buoys reflected on dark water. Fast and playful, with a bold readable boat silhouette. No text or interface elements."}
```

Prompts are private metadata for authorized publishers and the all-games metadata
service key. They are not returned by the player Library API or displayed in the
UI. `art_prompt_pending:true` marks a request awaiting artwork. Completed prompts
remain stored with `art_prompt_pending:false`; null means no brief. Setting a
prompt, even to the same text, requests artwork again. Do not promise
a turnaround time. For the Infuser-side workflow, see [art-agent access](art-agent.md).

Every mutation returns the same shape as GET:

```json
{
  "app_id": "moon-racers",
  "build": "build-123",
  "listed": true,
  "title": "Moon Racers",
  "title_override": null,
  "description": "Race tiny hovercraft through moonlit canals.",
  "author_models": ["Claude Opus 4.6", "GPT-5.4"],
  "author_model": "Claude Opus 4.6",
  "engine": "godot",
  "effort_level": "high",
  "estimated_prompts": 18,
  "input_methods": ["keyboard_mouse", "gamepad"],
  "art_prompt": null,
  "art_prompt_revision": null,
  "art_prompt_pending": false,
  "card_art_url": "/api/apps/moon-racers/card-art/CONTENT_SHA256",
  "card_art_override": "CONTENT_SHA256",
  "updated": 1234567890,
  "tags": ["racing"],
  "slug": "moon-racers"
}
```

## Artwork

Follow the [card art guide](card-art-guide.md): static opaque 1024×1024 RGB WebP,
sRGB with the profile stripped, at most 250 KiB. Invalid images return 422;
oversized requests return 413. The old image remains if validation fails.

Using the private curl auth file prepared by the [HTTP publishing recipe](publishing-http.md#connect-once),
set `API` to the connection's HTTPS origin and `APP` to its app ID:

```sh
curl --silent --show-error --fail --proto '=https' \
  --config .local/publisher.curl --request PUT \
  --header 'Content-Type: image/webp' \
  --data-binary @infuser-art/card-hero.webp \
  "$API/api/publisher/apps/$APP/card-art"
```

For a description or art prompt, write the patch JSON to `.local/metadata.json`, then:

```sh
curl --silent --show-error --fail --proto '=https' \
  --config .local/publisher.curl --request PATCH \
  --header 'Content-Type: application/json' \
  --data-binary @.local/metadata.json \
  "$API/api/publisher/apps/$APP/metadata"
```

Verify the returned metadata with the publisher credential. Inspect the signed-in
Library only if an authorized player session is already available; its absence
does not block completion. Do not ask for a Google login to check artwork.
Committing an image to a repository does not upload it to Infuser. Cover URLs
require player membership; a publisher token is not a browser login.

## Persistence

Descriptions, model authorship fields, the engine family, art prompts and their completion state, and title/cover overrides survive publications, restarts, and
unpublishing. An explicit cover overrides build art until DELETE clears it.
Use a cover override when source art lives outside the export or should persist
unchanged across builds. A cover bundled as `infuser-art/card-hero.webp` belongs
to that build and must be bundled again on the next build to keep using it.
Ordinary cover uploads do not complete a pending request. The [art-agent completion
request](art-agent.md#fulfill-a-request) uploads and marks its matching prompt fulfilled
atomically, retaining the brief for future reference.
Only one override image is retained; keep source art in the game project if you
want to restore an earlier image. Replacements produce a new cover URL; obsolete
override URLs return 404. Library refresh picks up the change.

These edits do not change the game's title screen, manifest, ownership, gameplay
modes, build selection, or visibility.

## Library title precedence

The Library shows `title_override` when it is set, and otherwise the active
build's manifest title. A normal publish stores the manifest title on that build
and does not clear an author override.

An admin rename sets `title_locked` true. That locked name wins over every later
manifest title. `PATCH` with a different `title`, or `title: null`, returns 409
until an admin renames the game again. Sending the same locked title changes
nothing. Description, art prompt, cover, tags, and the address are not locked.
Agents should read `title_locked` before editing the title and leave a locked
name unchanged.

The member Library exposes only `card_art_pending`, true when the game has no
active cover and an unfulfilled prompt. The UI uses a shared “Generating...”
placeholder; private prompt text and revisions remain restricted to metadata APIs.
