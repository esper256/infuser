# Infuser SDK 1.0 implementation plan

> **Implementation in progress.** See the [pilot instructions and evidence](sdk-versioning.md#target-1-pilot). The release criteria below still apply. For the current preview, see [SDK versions](sdk-versioning.md) and the [game API](public-api.md#game-sdk-and-saves).

[API strategy](#how-calls-reach-infuser) · [Compatibility](#how-compatibility-works) · [Implementation sequence](#implementation-sequence) · [Release criteria](#acceptance-and-release) · [Scope and test matrix](sdk-1-scope.md)

## Highlights and decisions

The goal is for a game published once to keep working after its source disappears. A later Infuser release should improve that game whenever its original build already supplies the necessary facts.

### Decisions after review

| Decision | Why I chose it and what it costs |
| --- | --- |
| Ship awards and personal bests | Exercise both services in the pilot before freezing the calls into games. Use private, discardable beta records. Defer public boards, trophy displays and feeds. |
| Put native SDK calls through Infuser Play | Use a private pipe on Linux so Play can update transport and keep credentials private. Defer Windows validation. Gameplay traffic stays on the game’s own connection. Existing direct HTTPS exports keep working. |
| Give authors one version choice | Set `sdk.target` once. Resolve the supported SDK and wire versions internally. Preserve legacy and preview defaults and never raise a target on an ordinary update. |
| Separate contract and platform certification | Prove the same Godot game works on web and native before freezing the API. Certify installation and handoff on each OS independently. An unverified platform stays in preview. |
| Support requests in both directions | Games report when players can interact. Infuser can request pause, resume, a checkpoint or shutdown while access is still valid. Games can decline unsafe requests. |
| Set a player experience minimum | Keep glyphs, binding-aware prompts, conflict recovery and tested starter projects in 1.0. Games own their menus and simulation. A late toolkit would miss the first generation of exports. |

### What counts as done

Publish a small game once. Put its source away. Earn an award with the service disabled. Upgrade only Infuser, restore the save and see the award recorded exactly once. Verify the same result with a frozen web export and a native executable. Repeat after a service rollback. Also [replay real games](#continuous-compatibility-testing) against each candidate host to catch behavior the example misses.

## What the game author writes

A game author should connect at startup, describe the game’s own actions and data, then call the SDK at meaningful transitions. The adapter owns authentication, transport, renewal coordination and error translation.

### A race game at load and at the finish line

```js
// Proposed additions to the existing web surface.
const { Infuser: api } = await import('/_infuser/sdk/v1.js');
const player = await api.ready;
const save = await loadMyProgress(player);  // game-owned schema
void api.achievements.reportEarned(save.earnedIds, { source: 'restore' });
// When the first screen can actually accept input
api.lifecycle.mark('interactive');

// At the real win condition, independent of the network.
if (!save.earnedIds.includes('forest_win')) {
  save.earnedIds.push('forest_win');
  scheduleNormalSave(save);
  void api.achievements.reportEarned(['forest_win'], { source: 'play' });
}
```

The example assumes a target 1 hosted launch. The two save functions belong to the game. Use a fresh empty list only for a confirmed new save. A failed load goes to recovery. The reporting helper resolves to a status even on a network failure. The session still exposes authorization loss.

### Same intent, idiomatic engine calls

```gdscript
# One Godot autoload on both Web and Infuser Play.
var result = await Infuser.report_earned(["forest_win"], "play")
```

```csharp
// Unity Web package. Await from an async game event handler.
var result = await Infuser.Achievements.ReportEarnedAsync(
    new[] { "forest_win" }, AwardSource.Play);
```

| The agent supplies | Infuser supplies |
| --- | --- |
| When the title accepts input, when play begins, which player earned what and which checkpoint is safe | Ready and session-ended signals, typed results, identity scope, bounded transport, duplicate protection and test scenarios |
| Actual action bindings, save schema, progress labels, intended game modes, tested exports | Prompt artwork and text, conflict chooser, editor setup, manifest checks, packaging and compatibility advice |

A standalone-capable game uses the optional connector before importing hosted modules. Installed adapters and generated examples handle absence. An expired hosted launch must never open a standalone save.

## How calls reach Infuser

Keep the current game origin and versioned HTTPS routes. All authenticated operations derive the profile, app, deployment, build, guest state and access window from the launch. The caller never selects another owner.

### One protocol, three entry paths

| Caller | Startup and lifetime | Request path |
| --- | --- | --- |
| Web, Three.js and web engine bridges | The player exchanges the launch once. The hosted SDK owns its heartbeat and gets context once per SDK instance. | Import `/_infuser/sdk/v1.js` once. Use same-origin session credentials, the current denial signal and the existing game API. |
| Infuser Play with Godot | Play pairs, verifies the exact archive, isolates saves, starts the game, renews the lease and leaves on exit. | For new exports, the autoload sends named SDK operations over a private pipe. Play calls the same HTTPS routes as web. Play owns the only native heartbeat. |
| Dedicated game server | The existing server helpers register, verify admission, report rooms and handle coordinator changes. | Keep the server credential and server routes separate. Gameplay frames and simulation remain game-owned. No publisher key in any game. |

### Native SDK transport

Use a private, bidirectional pipe bootstrapped through an inherited handle. Keep logs separate from framed messages. Play owns TLS verification, the launch bearer, Origin, deadlines and HTTP error mapping. The game verifies its save namespace and receives only the public context fields needed by the adapter. Never forward a raw context containing credentials.

- **Through Play** — identity, saves, awards, bests, environment and controller preferences, lifecycle requests, and any supported discovery or admission calls. A future multiplayer adapter may receive a short-lived ticket limited to the admitted connection.
- **Through the game’s own network connection** — gameplay frames, inputs, simulation state, replication and real-time traffic. The game communicates with its server or peers using the selected transport. Play never relays those bytes. Native multiplayer remains deferred.

Negotiate a framing version and allowed operations at startup. Use length-prefixed messages with request IDs, bounded sizes and outstanding calls, cancellation and one terminal result per request. Handle partial reads, out-of-order replies and a closed pipe without freezing the game. Treat a lost write reply as uncertain. Reuse each operation’s existing retry rules.

Prove this with ordinary Godot release exports on Linux before freezing the Linux binding. Windows validation is deferred and gates only the Windows binding. Require no custom networking or native extension from the game author. Test nonblocking reads, engine logging, maximum checkpoint payloads, process exits and Flatpak handle inheritance. If the prototype fails, revisit transport before freezing. Do not silently fall back to passing a token to a pipe-only build.

Keep direct HTTPS for existing exports. Preserve `INFUSER_LAUNCH_FILE`, envelope v1, the save namespace check and scoped token for that path. Declare the pipe version per export and check it before handing off a launch. For an older Play client, offer an update or an available web export. Document and test which certificate roots each shipped path trusts, certificate rotation and origin changes. Preserve old endpoints where required.

### Requests from Infuser

Offer the same typed handler registration on web and native. Deliver through the origin-checked web player bridge or the private pipe. Validate the sending window and launch. Use a closed set of request kinds with an ID, reason and remaining time budget. Unknown kinds have no effect.

| Request | Game response |
| --- | --- |
| `pause` / `resume` | Pause local play when safe. A live match may decline. Resume only a pause that Infuser initiated, preserving a player’s own pause. |
| `save_now` | Request a safe checkpoint before a scheduled interruption. Report completion only after confirming the write. A conflict, timeout or unsafe moment cannot be acknowledged as saved. |
| `closing` | Explain the impending exit, stop accepting new work and release resources within the remaining time. On native, request a graceful stop before forced termination when time permits. |

Acknowledge handled requests by ID with completed, declined, unsupported or failed. Deduplicate repeats. A missing reply expires at the deadline and never blocks the host indefinitely. A tab becoming hidden may prompt a pause. Returning to a visible tab may prompt a resume. Preserve the existing best-effort `onBeforeLeave` hook.

Warn before a planned update or visit cutoff while saves are authorized. A grace period must fit inside the authorization window. An unexpected revocation or expired lease ends access immediately, even with a pending request. Neither an exit callback nor a final save is guaranteed.

### Startup rules

1. Use one initialized client per game instance. Await context before loading player data. Keep the player wrapper’s own reads independent. Check the exact module URL during export and flag a stale legacy tag. Preserve old entry points and existing exports.
2. The shared game route prefix is `/_infuser/api/v1`. Keep `GET /context`, heartbeat, slots, checkpoints, presence, runtime and intent routes intact. Add small named resources through the same authorization checks. No localhost listener, generic proxy or downloadable native code.
3. Do not follow authenticated requests to another origin. Keep tokens out of game-facing examples, diagnostics, saves and packaged assets. A scoped launch credential is still sensitive. Preserve revocation and guest cleanup. Native save separation provides no OS sandbox.
4. Leave the current desktop claim header exactly `visits.v1`. Future companion capabilities use a separate negotiated field. Keep pairing, game API, export adapter and desktop installer versions independent.

> A transient outage can interrupt a call. An explicit session end stops protected work and offers a return to the Library. Feature denial alone leaves the rest of the session usable.

## How compatibility works

A target level records the behavior the author tested. It is an integer on the immutable build. The target does not restrict which compatible optional services an older game may discover.

| Version | Meaning | Change rule |
| --- | --- | --- |
| Manifest schema | How to parse the build document | Keep schema 1 for additive, negotiated declarations. |
| SDK major | Public game-facing methods and semantics | Keep the legacy URL and v1 module graph. A breaking surface gets another major and entry point. |
| Game API major | HTTP request, reply and error semantics | Freeze v1 routes. Split shared handlers before incompatible changes. Keep old aliases alive. |
| Target level | Observable behavior and defaults | Level 1 is the first frozen set. A new incompatible default requires an explicit opt-in. |
| Feature version | Semantics of one service | Preserve existing capability strings. Introduce a new name for incompatible semantics. |
| Package release | Exact adapter code, assets and dependencies | Pin a release and checksum in the project. Update deliberately. Never rewrite a published export. |

### The resolver

Authors set only `sdk.target` for new projects. Target 1 selects the v1 entry point and wire major 1. The publisher derives both and shows the resolved values at preflight. The server independently validates the result. Preserve the old `major` and `api_major` fields for preview projects. Reject contradictory declarations.

Undeclared games keep the legacy module. Preview builds without a target keep preview behavior. Record the resolved contract, export format and adapter release per build. Check actual requirements such as pipe support and wire compatibility. Avoid requiring every adapter patch release to appear on an allowlist.

**When to add target 2.** Require a new level only when a mandatory integration rule or observable default would break an existing guarantee and a named opt-in cannot express the change. Record a change ID, old and new behavior, migration steps and a regression fixture. Rendering already has an explicit opt-in. Preserve the old HD default and admin override. Compatible fixes, visual changes and optional services can ship at the current level.

### An update reaches old games in three ways

- Served web modules receive compatible fixes automatically. Test old parent modules with current lazy imports as well as fully frozen copies. Publish coherent module sets and retain old dependency paths.
- Frozen engine bindings keep their original operations. Play can update the HTTPS implementation behind the pipe. A dormant service can activate through an existing call. Adding a completely new operation to a packaged game still requires a new build.
- An agent choosing a new target sees a behavior diff and runs the old-save tests before beta promotion. No mandatory upgrade deadline. If safe execution becomes impossible, preserve data, identify affected builds and explain recovery.

## An upgrade without a rebuild

A host update can provide new services. An adapter update changes what a game can ask for. Raising a target changes behavior the author has agreed to test. Keep those three actions independent.

### Worked example across releases

| Release | What the player sees | What changes |
| --- | --- | --- |
| First compatible host | The game shows its normal finish screen. The player’s checkpoint records a medal. | The host accepts the catalog but has awards switched off. The binding resolves unavailable. |
| Awards enabled | On the next normal save load, the medal appears in the player’s records. | The original binding discovers the service and resubmits the earned set. No new client, adapter or game package. |
| Later trophy shelf | The Library shows the player’s medal. Restored medals stay quiet. | The Library reads the private records. Old game code remains unchanged. |
| Later season challenge | The game continues to work during the event. Only games submitting eligible evidence participate. | A host cannot infer historic race times from the medal. A genuinely new game event needs a new integration. |
| Later target 2 | An untouched game still behaves as a level 1 title. | The new-project template may opt into 2. Existing authors get a diff and migrate deliberately. |

### Rules for mixed versions

- **New tool and old host.** Keep publishing an existing compatible project at its saved level. Reject a new level or declaration format the host cannot retain. Never strip fields automatically. An older tool reading the proposed strict target must also fail before upload.
- **Old game and new host.** Resolve by its stored declaration. Ignore unknown optional response properties and new capability names. Preserve absent versus null values, old errors, ID meanings and limits. Never add unrecognized variants to a closed enum.
- **Old adapter and new service.** Use an existing negotiated call or leave the feature unavailable. Keep optional additions out of eager named imports. Test that missing artwork, helpers and optional providers have a safe fallback.
- **New build and previous saves.** Compare declarations, required calls, export coverage, catalog IDs and save readers before activation. New save formats need tested forward migration and rollback recovery. An SDK update cannot infer the game’s schema.

> Stability is assigned to a specific contract and adapter combination. A service may be stable and switched off. A live service may still be experimental. Neither state changes a player’s permissions.

## The publishing contract

Keep one project file. Put new authoring fields inside the already strict SDK declaration so an older publisher rejects the project instead of silently erasing a top-level extension. The following is a proposed excerpt.

```json
{
  "sdk": {
    "target": 1,
    "required_capabilities": ["identity.v1", "cloud_checkpoints.v1"],
    "features": {
      "achievements.v1": {
        "items": [
          {
            "id": "forest_win",
            "name": "Forest champion",
            "description": "Win the forest race.",
            "icon": "awards/forest-win.webp",
            "hidden": false
          }
        ]
      },
      "bests.v1": {
        "items": [
          {"id":"forest_ms", "label":"Forest finish time", "unit":"ms", "order":"min", "rules":1}
        ]
      }
    }
  }
}
```

The complete project also declares modes, save groups and export paths. Generate format-specific adapter versions and tested control claims from the export report. Omit unused feature blocks. A declaration says what the game can send. It never grants permission or requires a live service.

### From project to retained build

1. Add a sibling `sdk_contract` advertisement to publisher capabilities. List accepted targets, their resolved contracts, declaration versions and limits. Retain the existing `sdk.capabilities` array for active services. An old host lacking the new advertisement cannot take a target 1 publish. Fail early with upgrade instructions.
2. Parse the new fields at the CLI and build request boundary. Reject typos and oversized or unknown declarations. Keep paths and credentials local. Redact hidden labels, descriptions and icons from discovery, diagnostics and pre-unlock displays. Canonicalize the validated definitions server-side and return the effective target, feature list and digest in build status. Verify them before promotion.
3. Preserve the old strict `sdk_manifests` JSON. Write target, definitions and export descriptors atomically in a separate build-keyed record. Protect against older catalog writers. Keep an app-wide ID history beyond build pruning. A beta stages definitions privately. Promotion reserves IDs transactionally.
4. Check requirements at create, promotion, web launch and native launch or claim. Pin to the exact build, including queued updates. Recheck authorization at use. Missing optional storage never blocks launch.

> Install compatible readers before enabling writes. Refuse a server downgrade that would ignore active targets or lose data. Verify backup, restoration, pruning and mixed-writer behavior before publishing the first level 1 game.

## Optional services and player records

The SDK implements each call before its service goes live. Bindings implement real transport and return a useful fallback. A permanent no-op cannot activate later.

### Discovery and operations

On each launch read active services from context, including `achievements.v1` and `bests.v1` when enabled. Intersect them with the local adapter and the build declarations. Expose `Infuser.supports(id)` as a local hint. Optional helpers perform this check internally. Recheck each launch. The server decides permission on every request.

| Proposed call | Wire contract under the v1 game prefix |
| --- | --- |
| `achievements.reportEarned(ids, {source})` | `PUT /achievements/v1/earned` with {ids, source}. Source is play or restore. An empty list resolves locally as skipped. Return {status, added} with new IDs for live play and an empty added list on restore. |
| `achievements.list()` | `GET /achievements/v1/earned` returns {status: "ok", ids}. Only the current player’s earned IDs. An unavailable read never masquerades as an empty account. |
| `bests.report(id, value, {source})` | `PUT /bests/v1/{id}` with {value, source, rules}. Take the rules version from the catalog. Return {status, value} with the durable best on success, including unchanged values. |
| `lifecycle.mark(phase)` | `PUT /lifecycle/v1/{phase}` with an empty object. Require `interactive` on target 1. Keep `gameplay` optional. Accept repeats idempotently. Retain only the first observation per launch and phase. |

### Results for award and best writes

- **recorded** means durable, including duplicates. Report the same facts again safely. **unavailable** means no active provider or an unsupported adapter. There is no implicit queue. An absent helper on a pre-1.0 host needs a guarded lookup in portable author code.
- **retryable** means persistence is uncertain, including a lost reply, network interruption, timeout, rate limit or temporary server failure. **rejected** covers invalid input or denied access. Supply a stable code. Explicit session termination also ends the session.
- Use HTTP 200 for confirmed writes, 400 or 422 for invalid requests, 401 or 403 for access failures and 429 for rate limiting. When a provider switches off, return a feature-specific unavailable code. Never reinterpret an arbitrary 404 as success. Keep existing error envelopes on old routes.
- Give optional reports a five-second deadline. Cancel on disposal. Restore from normal saves at the next appropriate load. Bound request rates and batch long restores. Never block play or retry indefinitely. A transient lifecycle marker has no durable acknowledgment.

## Achievement and score rules

An achievement is a permanent fact about one player within one deployment of a game. A personal best is an ordered value under a defined ruleset. Neither is an instruction to broadcast to other players.

### A deliberately small first store

| Topic | Rule |
| --- | --- |
| Definitions | Per game, allow 128 awards and 32 bests per build. Use lowercase ASCII IDs beginning with a letter, then letters, digits, underscores or hyphens, at most 48 characters. Limit labels to 80 characters and all new declarations to 32 KiB inside the existing 96 KiB build request. |
| Meaning | Bind each ID to its original meaning. Preserve the issuer’s ID history across pruning. A retired ID cannot be reassigned. Changes to the scoring rule, unit or comparison need a new ID. Preserve older builds’ definitions. |
| Credit | Validate the full batch. For play require IDs in this build. Restore also accepts retired IDs in this game’s history. Atomically union IDs under source game, deployment and profile. Store first recorded time and source. Never infer an earlier earned date. Cap requests at 128 IDs and 8 KiB. |
| Permissions | Guests receive unavailable for both stores. A visit can earn only within its authorized host deployment. Shared world completion alone gives nobody personal credit. Use the authenticated launch to select the store. |
| Presentation | Celebrate only a newly inserted live award. Suppress restore, duplicate and unconfirmed notices. Defer the shelf and sharing. Future platform notices must be accessible, quiet and optional. Keep hidden labels off public listings and feeds. Packaged secrets are discoverable. |
| Long-term | Active definitions, including hidden ones, count for completion. Retired awards stay in history and leave the denominator. Missing support or zero definitions means no percentage. No XP or retroactive season ranking. |

### Catalog lifetime and beta rehearsal

Allow an optional plain-text award description, an optional build-relative icon and a display label for each best. Validate description length (up to 256 characters), artwork type, dimensions, byte limits and paths during publication. Use a generic icon when absent. Copy validated artwork into content-addressed catalog storage and keep references with the definitions after build pruning. Account for it in storage budgets, backup and deletion.

Give each web beta a private store keyed by beta build and uploader. Exercise the real award and best handlers, including restore, duplicate submissions and lost replies. A recorded result there lasts only for that beta. Discard its records and staged definitions on replacement or discard. Promotion activates definitions and retained art atomically, then drops beta progress. Never reserve permanent IDs during rehearsal or copy beta scores into live play.

### Why the score API stays narrow

Ship both stores in the pilot. Atomically keep one minimum or maximum per profile, deployment, source game, metric and rules version. Reject mismatched rules. Duplicate reports and worse values leave the best unchanged. Accept finite safe integers up to 2,147,483,647 in magnitude for cross-engine consistency. Preserve zero and distinguish a missing value. Allow absolute high-water progress on a named goal. Never sum two device totals. Store a recoverable best in the player save and report on restore. A future board may use consenting players’ eligible bests. It cannot reconstruct unreported matches, timestamps or prior seasons.

> Plan deletion, backups and scoped export for both stores. An old save cannot undo a recorded award. If an owner resets or deletes data, prevent stale automatic restores from silently reversing that decision. Until reset semantics exist, offer no separate award-reset control.

## Player experience and controls

A small set of local helpers should make the right behavior easier than custom glue. These calls work from engine signals and current bindings. None requires a request per frame.

### Target 1 player guarantees

Apply these requirements to the paths a game offers. Supply working defaults in the adapters and starters. A missing declaration cannot excuse a failed save or stuck input.

| Requirement | How to verify |
| --- | --- |
| Mark `interactive` once the first usable screen accepts input. | Observe the mark in a built export. Never synthesize it from context, iframe load or a timer. A reporting outage must not prevent play. |
| Preserve progress on a failed load. Show uncertain saves and offer recovery. | Inject load failure and a lost commit reply with `sdk check`. Assert no overwrite of the affected data before recovery. |
| Honor mute before the first sound and respect supported accessibility preferences. | Trace initial settings and changes. Check actual audio, motion, contrast and readable text on devices. |
| Clear held input after focus loss or disconnect and recover after reconnect. | Simulate blur and hot-plug. Confirm a fresh press is required and test with physical pads. |
| Provide a reachable pause, back or exit route and a full path for each advertised input method. | Play through menus, gameplay and recovery with each method. Browser Escape alone is insufficient. A live match may offer exit instead of pause. |

Report failures with the exact export and a remedy. Separate automated results, human playtest evidence and advisory guidance. An untested path remains unverified. Manifest checks alone cannot certify gameplay.

### Environment and launch milestones

| Surface | Default behavior |
| --- | --- |
| environment.current() and environment.subscribe(fn) | Return a snapshot and an unsubscribe function. Deliver only changes. Expose visibility, focus, suspension, audio mute and gain, locale, usable rectangle, motion, contrast and text scale. Distinguish unknown from false. |
| Web and native sources | Use host settings, then platform or engine values, then safe defaults. Supply a full viewport, zero insets, normal gain and text scale, and game-language fallback. Use BCP 47 tags. Never key a save by language. |
| Focus and sound | Clear held input on focus loss, disconnect and resume. Require fresh presses. Pause local simulation where safe, keep multiplayer state explicit and honor browser audio unlock. Apply mute before playback. No dependence on a last unload callback. |
| Milestones | The host knows launch start. SDK ready means context was obtained. Only the game knows when input works and gameplay begins. Last opened can use a launch. Continue needs a real destination. |

### Prompts should follow the binding

```js
// resolveBinding is supplied by the game or engine integration.
api.input.bind('jump', () => resolveBinding('jump'));
const hint = api.input.prompt('jump', { device: activeDevice });
// { glyph, text, accessibleLabel } with a text-only fallback
```

Provide one versioned, locally available set of original scalable glyphs, raster fallbacks and accessible names for common controller families, keyboard and mouse. Keep existing layout overrides and standard-mapping checks. An unknown layout gets neutral position text when the position is known. An unmapped control gets the engine’s actual label.

Use the engine action map for gameplay and prompts. On rebinding, invalidate both. Track deliberate input per device or local seat. Ignore stick drift and the press that connected the controller. Let the game draw its own prompts. The Library controls its own hints.

Keep device settings local, small and scoped. Preserve existing browser behavior, including beta sharing. In native builds use the isolated local directory. Storage failure falls back to memory with an honest persistence flag. No progress or achievement evidence belongs there.

## Saves, identities and interruptions

Keep existing save APIs intact. Prefer checkpoints for new cross-format games and provide an adapter that helps authors handle conflicts. A game with working slot saves can continue to use them.

| Boundary | Required behavior |
| --- | --- |
| Ownership | Derive scope from the authenticated profile and deployment. Keep home, borrowed game, guest and private beta boundaries. Do not key on email, title, slug or credits. A local controller seat does not grant a second account. |
| Loading | Distinguish confirmed empty, loaded, newer schema, conflict and unavailable. A load failure must never lead to writing defaults. Use the same logical schema on Web and native. A new save migration needs an old-reader recovery plan. |
| Slots | Preserve the versioned JSON API. A stale write fails. Reload, retain local edits and let the player resolve. No automatic slot-to-checkpoint conversion. |
| Checkpoints | Declare files, submit a complete group and include a concise optional summary. Preserve JSON, binary encoding and existing size limits. Retry an uncertain commit with identical ID and bytes. A conflict remains a first-class outcome with both revisions. |
| Exit and resume | Save at meaningful boundaries, mark pending work and show uncertainty. Use existing before-leave support where available. Resume only from a compatible revision or a verified active destination. No promise of offline durability. |
| Recovery | Preserve old executable assets, server dependencies, manifests, protocol versions and integrity hashes. Restore into disposable storage. Retain compatible data readers. An executable rollback alone cannot reverse a save migration. |

### What the SDK should do for the agent

Give every supported engine a working load, save and resolve sample, a simple conflict chooser, and an opt-in helper that serializes writes per group. Preserve the exact pending payload during uncertain writes. Make the game responsible for choosing a checkpoint boundary and understanding its file contents.

Keep the existing server limits authoritative. Test full-sized serialized responses against each copied reader, including native Godot’s response ceiling. Do not increase storage ceilings past what old clients can read. History can display the server timestamp when no game summary exists.

> No automatic import from a demo, another installation or another account. A later transfer must establish ownership, preserve destination data and give an explicit recovery path. Keep shared-world authority separate from personal progress.

## Multiplayer and the Library

Keep existing multiplayer contracts working, including games that never adopt the new target. Freeze the meaning of established actions. Certify each transport with independent evidence.

### Preserve the distinctions players depend on

| Situation | What happens |
| --- | --- |
| Ordinary Play | The Library opens the game. Independent co-op commonly starts a fresh joinable room. A persistent shared game can offer Continue. Use the solo checkbox as one example. An unrelated full party should never strand an independent-room player. |
| Join Friend | Consume the intent at most once. Pass the exact player and session through admission. A lost response, mismatched build or vanished target returns a useful choice. Never silently create a replacement world. |
| Presence | Keep title, solo and multiplayer meanings. A read cannot acquire a backend. Show joinability only after explicit game confirmation. Derive party size from actual room membership where possible. Expire stale reports. |
| Dedicated run | Distinguish launch, lease, process, game session and connection. Keep acquisition repeatable, release fenced, admission atomic and cancellation bounded. Report ended once, then idle after the lease is gone. |
| Interrupted connection | Preserve exact targeting and reservation rules. Reconnect only while the same run can accept that player. A peer host leaving ends its room. A new room gets a new ID. |
| Update | Keep old client and server artifacts paired while draining. Queue a replacement atomically. Refuse incompatible joins and offer reopen. An update must never silently move a player to another save namespace. |

### What can come later

Keep parties separate from seats. Invitations can carry an exact destination after policy checks. Future rich presence can use scoped, expiring labels and game-defined IDs. Skip freeform presence text. Keep the current single intent supported. Add distinct negotiated intents only with a real consumer.

Keep chat, voice, private notifications, moderation and identity selection in Infuser. Games receive neither messages nor microphone data. UI overlays follow existing privacy controls. Keep historical diagnostics short-lived and separate from collectible progress.

Preserve browser Escape handling and an always-reachable pause or back action. Let native engines use platform-appropriate bindings. Test accessibility and orientation on each claimed format. The Library should describe what a player can actually do on the selected launch path.

## Engine packages and agent workflow

Ship a tested starting point for each supported integration. Agents should make decisions about the game and be able to reuse all platform plumbing.

| Package | What it contains and how it updates |
| --- | --- |
| Plain web and Three.js / Vite | One optional connector, TypeScript declarations, local mock, conflict chooser, action resolver and a runnable game. Use the canonical origin import with bundler guidance. Keep readable legacy exports and exact module paths. |
| Godot 4 Web and native | One versioned add-on, autoload, setup check, common typed methods and signals, import-ready glyph atlas, conflict scene and export presets. Package the web bridge with the PCK. Use the Play pipe for new native exports. |
| Unity Web | Pin a package release and lock file. Include async C# bindings, a WebGL bridge, main-thread completion, cancellation on disposal, stripping checks, input-map examples and an editor validation pass. Keep preview until IL2CPP evidence exists. |
| Node dedicated | Pin the existing server helper tree including transitive imports. Supply a shared-world and an independent-room starter. Keep server-only privileges outside browser packages. Certify separately. |
| Other engines | Document the HTTPS contract and a small Wasm-to-JS example. Keep Bevy and other native ports outside the support promise. A working web export alone does not qualify an engine. |

### One reference, small adapters

Keep versioned operation definitions, payload examples, expected results and failure cases together under `sdk/contracts/`. Generate Godot dispatch tables from these definitions. Check TypeScript types, bridge operation coverage, request shapes and generated reference tables. Handwrite engine lifecycle code. Run the same JSON vectors against Rust, web, GDScript and C# wherever each operation is supported. Fail CI when an adapter claims a call it cannot dispatch.

### Proposed CLI flow

```sh
infuser sdk init --engine godot --target 1
infuser validate-game infuser.game.json
infuser sdk check . --offline
infuser sdk check . --credentials .local/GAME.credentials.json
infuser publish .local/GAME.credentials.json .
```

Init prints a proposed diff for existing projects and never overwrites an adapter silently. Offline checks exercise the built export with disposable fixtures using the [compatibility harness](#continuous-compatibility-testing). Online checks read capabilities and compare the intended export without publishing. Report the exact file, fix and effect on the player. Automated migration tooling can follow in 1.x. Until then supply a target diff and manual upgrade recipe. An ordinary publish leaves the pinned version alone.

## Implementation sequence

Use small changes that can land safely with the new target disabled. See the [verification matrix](sdk-1-scope.md#verification-matrix) for the evidence to collect. W01 through W05 establish the foundation. Begin the cross-format example in W05. W09 can run alongside the core release work once its prerequisites land. Record any remaining gaps in the support table at W10.

| Work | Depends on | Deliverable | Exit condition |
| --- | --- | --- | --- |
| W01 | Start | Freeze the baseline | Inventory deployed dependencies without collecting player data. Pin v1 browser and copied Node graphs alongside the legacy fixture. Capture a current Godot export. Verify baseline launch and save recovery. |
| W02 | W01 | Define the resolver and documentation rules | Derive versions from the author’s target. Define the player guarantees, compatibility checks, change IDs and conformance vectors. Classify each rule as invariant, versioned contract, default, limit, deferred service or permanent exclusion. |
| W03 | W02 | Add safe storage and readers | Add build declarations and permanent ID history. Install readers first. Prove backup, mixed writers, downgrade refusal and no behavior change for old games. |
| W04 | W03 | Wire the publisher and admission | Negotiate capabilities, validate the declarations, read back effective values and verify on promotion and launch. Test an old CLI, old host, beta, rollback and two export formats. |
| W05 | W04 | Prove both directions | Prototype the Play pipe. Exercise generated Godot bindings, discovery, host requests, interactive marks, awards and bests on web and native. Freeze the race game and begin catalog replay at the first pilot publish. |
| W06 | W05 | Store awards and personal bests | Run both real services during the pilot. Verify isolation, discarded betas, retained artwork, deletion, duplicate and concurrent writes. Replay W05 unchanged against both host generations. |
| W07 | W02 | Ship input and environment helpers | Build the glyph pack, action resolver, environment signals, milestones and local preference integration. Test remapping, disconnect, focus, mute, resizing and accessibility. |
| W08 | W04, W05, W07 | Finish the author kits | Ship web and Godot starters, a conflict chooser, setup and built-export checks. Publish a dual-format build. Verify round-trip saves and an independent integration using only the recipe. |
| W09 | W05, W07 | Bring preview paths through the same checks | Compile Unity Web and run Node, WebRTC and PeerJS fixtures. Attach independent evidence to each support claim. Keep any unproven path in preview. |
| W10 | W06, W08 | Freeze the core | Verify the player guarantees, unchanged-game upgrade, catalog comparison and rollback. Publish the support matrix and release notes. Enable the new-project default. Certify each platform separately. |

## Acceptance and release

The most important test runs the exact game artifacts against two generations of the host. Rebuilding the game invalidates that test. Record SHA-256 digests and the versions of every engine and adapter used.

### The unchanged game test

1. On a disposable host accepting target 1 declarations, publish one race game with its web and native exports. Disable awards. Earn a medal and save. Confirm the response is unavailable, no platform award exists and the save succeeded.
2. Upgrade only the host. Restore on another supported device under the same player and deployment. Verify one durable record and no replayed notice. Repeat with an old save, two concurrent devices, a lost reply and a new live award.
3. Switch profiles, create a guest, test a private beta on web, visit a second group and revoke access. Check every boundary server-side. Confirm that an old game with no award call earns nothing automatically.
4. Disable the service and return to the previous compatible host. Verify startup, previous saves and retained awards on re-enable. An unsafe downgrade must be refused. Repeat with a copied SDK and the currently served module.

### Continuous compatibility testing

A target preserves defaults. The host still supplies JavaScript on every launch. Keep the deep race-game test and use the same harness with real published builds to catch unexpected dependencies.

- **Every PR** runs a representative set of frozen legacy, preview and target 1 fixtures against the candidate, including served and copied helpers.
- **Every host release candidate**, starting in the pilot, replays each active target 1 web build headlessly on an isolated test installation. Also exercise available older games against their own documented expectations. Use private copies of authorized artifacts, synthetic profiles and saves, fresh credentials, and blocked external traffic. Never run against live player accounts or publish private games as CI fixtures.
- **Periodically and before claiming support**, rerun physical device, installed engine, sleep, reconnection and extended multiplayer checks. The headless run cannot establish those claims.

Compare the same build digest, scenario and time budget on the previous compatible host and the candidate. Check context, any expected save load, the required target 1 interactive mark and absence of session errors. For games that require input before a transition, supply the recorded test action. Use the same harness in `sdk check` to inject a failed load and verify the game never overwrites that progress.

Block a release for confirmed host regressions. Report known title failures, missing dependencies and inconclusive runs separately with coverage gaps and follow-up owners. A pre-existing failure alone cannot veto a host release. Keep private evidence minimal and exclude player data.

### Evidence needed for each claim

| Claim | Evidence required |
| --- | --- |
| Web core | Legacy, preview and target 1 games on current and previous compatible hosts. Mixed import generations, optional absence, revoked sessions, load conflict, rollback, interrupted activation, production CSP and offline failure. |
| Godot contract | Run one frozen Godot export pair on web and native with round-trip saves, both stores and host requests. Verify the Linux pipe before freezing that binding. Keep Windows on the preview path until validated separately. |
| Desktop certification | For each Windows x86-64 and Linux x86-64 environment, including Bazzite Flatpak, test installed login, pairing, cache, update, guest isolation and web-to-native saves. |
| Input and accessibility | Physical Xbox, PlayStation and Nintendo-style controllers, two devices, unknown mapping, keyboard and touch. Verify focus recovery, glyphs, readable text, reduced motion, narrow layouts and a complete playable route. |
| Additional adapters | Unity 6.3 LTS IL2CPP export, callback lifetime and stripping. Independently authored Node and PeerJS games. Physical sleep and full TURN renewal for WebRTC. Test stale admission and relay-only play. |

**Core release.** Require the web and Godot contract evidence, working starter kits, common controls and recovery, and the target 1 player guarantees. Exercise a real native export before freezing the wire. Keep these foundations in 1.0 because the earliest games may never rebuild to adopt them.

**Separate certification.** The full installed Windows and Linux journeys, extended hardware matrix and additional adapters gate their respective claims. An unverified OS or adapter stays in preview without delaying core release. Keep the legacy preview field and publish status per feature, adapter and platform.

## Rollout and long-term ownership

Use the existing [maintainer guide](sdk-contract.md), [versioning guide](sdk-versioning.md), engine recipes and test journeys. Avoid duplicating a second normative SDK manual. Publish a compact generated reference and link to it from the tasks agents already perform.

### Change the existing project in place

| Area | First implementation locations |
| --- | --- |
| Versions and publication | `src/sdk_contract.rs`, `src/manifest.rs`, `src/publisher.rs`, `src/platform.rs`, `src/portal/publication.rs` and both launch paths. Keep declaration persistence outside strict legacy JSON. |
| Game requests | `src/portal/sdk_v1.rs`, `src/portal.rs` and `sdk/v1/`. Remove the stale connections scaffolding comment. Keep old responses stable. Test the hosted loader and optional connector. |
| Engine adapters | `examples/godot-web/addons/infuser/`, `sdk/unity/`, `sdk/server/` and `desktop/src/client.rs`. Preserve the existing direct HTTPS path while negotiating pipe support separately. |
| Agent instructions | `docs/agents.md`, `docs/sdk-versioning.md`, `docs/game-controls.md`, `docs/launch-intents.md` and the engine recipes. Correct the advertised-only instruction, exact import rule, Escape scope and co-op example. |
| Maintenance | `docs/sdk-contract.md`, `docs/developer-testing.md`, `docs/roadmap.md` and the CI journeys. Replace completed plan text with evidence and current limits. Keep obligations close to code. |

### Order of deployment

1. Land the fixtures, resolver, readers and rollback guard while advertising only current support. Rehearse a backup and restoration on disposable data. Audit the catalog for mixed tags and copied adapters. Unknown dependencies stay explicitly unknown.
2. Release compatible hosts, then pinned tools and kits. Accept level 1 only on test installations during the pilot. Run two independently integrated games. Require a successful upgrade with source unavailable and inspect the support matrix.
3. Enable production declaration acceptance after the gates pass. Offer target 1 for new projects. Show existing authors a short opt-in diff when they work on the game. A missing author never starts a countdown.

### Maintenance rule

Every proposed restriction must say which player experience it protects, how long it applies and what evidence would allow it to change. Preserve all 20 permanent exclusions and 58 agreed deferrals. Keep existing functionality in those areas working. See the [scope decisions](sdk-1-scope.md) for the full inventory.
