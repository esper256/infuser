# Changing the game SDK

Infuser maintainers should assume the source of a published game may be gone.
An upgrade must keep its identity, progress and launch behavior intact. The target 1 contract is separate from
the preserved preview major. Update [the migration catalog](../sdk/migrations.json)
and [agent recipes](sdk-upgrades.md) together for every new target. For current behavior see [version admission](sdk/README.md#choose-the-target)
and the [public API](public-api.md#game-sdk-and-saves).

## Before changing a contract

1. Check the [manifest validator and capability list](../src/sdk_contract.rs),
   the [browser module](../sdk/v1/infuser.js) and the [wire adapter](../src/portal/sdk_v1.rs).
   Keep manifest schema, SDK major, wire major and feature versions independent.
   A capability describes availability on this host. Games still need the
   relevant manifest declarations and permissions.
2. Update the relevant contract page with request and response examples,
   absent versus null values, limits, ownership, errors and retry behavior.
   Preserve the existing error envelopes, including string errors on older
   routes. Treat a new required field or changed interpretation of an ID or
   enum as a breaking change even if the JSON still parses.
3. Keep legacy entry points and deployed majors working together. Use a new
   capability version or API major for incompatible changes. Split handlers
   when behavior diverges. Optional additions need a fallback on older hosts.
   Never silently substitute a different SDK, save namespace or public service.
4. Exercise the change against [old and current clients](developer-testing.md#sdk-compatibility).
   A served module can receive compatible fixes. Games may also bundle copies
   of helpers, including lazy imports and server code. Test both paths.

### Target 1 compatibility checks

Keep the [v1 contract assertions](../tests/support/sdk_v1_contract.mjs)
and the HTTP journeys for slots, checkpoints, lifecycle and records passing
against the served module. Additive fields are allowed. Keep the old preview
status for untargeted games. The target and the host's publication policy
are independent.

The target 1 receipt hashes UTF-8 compact JSON of the validated declaration
after resolving defaults, sorting object keys recursively and retaining array
order. Keep the [golden digest](../src/sdk_contract.rs) stable. Stored JSON
may use a different key order. Compare typed declarations without rewriting
historical bytes.

## Hosted startup

Preserve the engine's `index.html` so the same export works outside Infuser.
In hosted play the top-level player sets `window.infuserHosted`. A same-origin
game can read it from `window.top`, even in a nested engine frame. Opening
the game host directly does not create a hosted launch.

The host adds the selected SDK module when serving a hosted entry page.
Keep an existing exact import intact. Older helpers that look for a script
tag need an explicit module tag if the entry page is too large or UTF-16.
New helpers can check the host flag and import the SDK directly.

See [HTML injection](../src/hosted_sdk.rs) for parsing and size limits. Only
select standalone mode when hosted configuration is absent. Failed hosted
authorization must remain visible.

### Browser v1 launch context

Preview v1 and target 1 share the [served module](../sdk/v1/infuser.js).
Importing it starts one context request. Each attempt has a **10-second
timeout**, including for existing preview games. A timeout rejects
`ready`. The SDK never retries automatically or switches to standalone play.

After a timeout, network failure, HTTP 408, 429 or 5xx, an explicit
`retryReady()` starts a new attempt and replaces the exported `ready`
promise. Concurrent callers share that attempt. Previously captured
promises keep their original result. Success, permanent denial and a
stopped session do not start another request.

The target arrives in the context. Until it resolves, `version.status`
reads `"preview"` even for target 1. After a successful launch it reads
`"stable"` for target 1 and stays `"preview"` for untargeted v1 games.
See [launch and recovery](sdk/api.md#launch).

## What older games depend on

| Contract | Preserve across releases |
| --- | --- |
| [Identity and storage](architecture.md#identity-and-storage) | The opaque player ID, host deployment and guest lifetime determine whose progress opens. Test home play, repeat visits and expired access. |
| [Slots](public-api.md#game-sdk-and-saves) and [checkpoints](cloud-save-design.md) | Keep both APIs. Never implicitly convert slot data. A checkpoint replaces the whole group, including omission of deleted files. Preserve conflict candidates and bounded history. The game owns its schema. |
| [Runtime](runtime-sessions.md) | Keep launch-time warming for older builds. A title screen using on-demand acquisition can read presence without waking a server. A lease is distinct from a process, game session or connection. |
| [Presence](presence.md) and [intents](launch-intents.md) | Ordinary Play opens the game. The game reports joinability and atomically admits the final seat. Discovery grants neither permission nor a reservation. |
| [Peer rooms](peer-hosting.md) and [PeerJS](peerjs.md) | Independent rooms require relay fallback. Host departure ends that run. A replacement must have a new identity. |
| [Dedicated sessions](dedicated-sessions.md) | A process may host a shared run or multiple explicit runs. Keep gameplay frames intact. Verify exact admission and bounded reconnects with a surviving process and reservation. |
| [Publication](agents.md#later-updates) | Agents choose when to upload runnable artifacts. Keep the client and server paired while draining. An old client must reopen before joining an incompatible server. |

## Failure and retry cases

A generic retry loop can create duplicate side effects. Preserve the following
distinctions in compatibility tests.

| Operation | Required retry and failure behavior |
| --- | --- |
| Checkpoint commit | Retry identical ID and body. Recover the original result, including conflict. Never invent a new ID after an uncertain write |
| Slot save | A stale version fails. Reload and resolve the conflict. Slots have no retry receipts. |
| Backend acquisition | Repeated acquisition adopts the live lease. Recover status after uncertainty. A delayed release cannot end a newer lease |
| Dedicated preparation | Reuse the same attempt ID and body while the attempt and coordinator are live. Cancelling or consuming it cannot open a second connection. |
| Server room reports | Full sequenced snapshots. Duplicate reports do not renew freshness. Re-register after coordinator change |
| Join intent consumption | Consume at most once. If the response is lost, return to the title screen. |
| Exact join/resume | Keep the target on every attempt. Ended/full/departed/draining outcomes never create a replacement world |
| Cancel/startup timeout | Bound pending work even when cleanup cannot reach the server. Never admit a cancelled player later. |

## SDK release gates

No capability becomes stable by appearing on this list. Keep unverified
adapters explicitly in preview, even if the underlying wire contract passes.

- Keep the [frozen preview and copied Node helpers](../tests/fixtures/sdk-preview-1/README.md)
  alongside the existing [legacy fixture](../tests/fixtures/legacy-sdk/README.md).
  The [compatibility journey](../tests/compatibility_journey.rs) also exercises
  the currently served SDK. [Private importer captures](publication-capture.md)
  help test uploads but cannot replace runtime and save recovery checks.
- Run the failure cases above and [real game and device checks](roadmap.md).
  Verify cross-group isolation and revocation with real visits before freezing
  identity, saves and sessions. Exercise cloud JSON and binary helpers through
  the main import, including a lost reply and conflicting writes.
- Publish the exact stable surface and supported adapters. Review an optional
  per-capability stability map with old consumers before adding it. Preserve
  the existing string list, names, admission rules and global preview status
  during that work.
- Avoid calendar-based retirement. Inventory affected stored builds and offer
  an explicit migration before removing support. If a dependency or security
  failure prevents safe play, explain the unavailable path and preserve data.

The [1.0 release checklist](development/sdk-release.md#acceptance-and-release) includes durable
awards and personal bests, the target 1 player guarantees and replay of
unchanged games. Exercise web and native Godot before freezing the contract.
Certify individual platforms and additional adapters separately. Offline
durability, native multiplayer and large-world storage remain deferred.
See the [roadmap](roadmap.md#design-before-expanding).
