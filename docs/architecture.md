# How Infuser fits together

Start at the boundary you are changing. Keep the observable contract in its
linked guide and exercise it with [disposable fixtures](developer-testing.md).

| Boundary | Start in | What must survive a change |
| --- | --- | --- |
| Library | [Website routes](../src/portal.rs) and [shared UI](../web/clubhouse.js) | A tab stays with its selected profile. Website credentials stay off game origins. See [Library design](themes.md). |
| Publishing | [CLI](../src/publisher.rs) and [upload handler](../src/portal/publication.rs) | A failed update leaves the active build playable. Use the [publisher API](public-api.md#publisher-credentials) for limits and validation. |
| Running a game | [Launches](../src/portal/games.rs) and [SDK](sdk-contract.md) | Game hosts exchange a one-use launch ticket for scoped access. Preserve the build, player and deployment throughout play. |
| Server lifecycle | [Controller](../src/controller.rs) and [Docker](../src/docker.rs) | A sleeping persistent world keeps its storage. A stop must win over late startup. [Leases](runtime-sessions.md) express demand separately from gameplay sessions. |
| Infuser Play | [Companion](../desktop/README.md) and [shared protocol](../src/native.rs) | Pairing, installing, updating and running a game have different trust and cleanup rules. |
| Installation | [Operator guide](operations.md) | Keep installation-specific configuration, credentials and recovery records private. |

## Identity and storage

[Authentication](../src/platform/identity.rs) binds a provider subject to an
account. A verified email can claim an invitation. Never use a mutable email to
link providers or rekey data. Historical fields named `email` can contain
immutable storage handles. Use the stored player ID.

Operator authority belongs to the account. Games, progress, admin rights and
publication credentials belong to a [profile](profiles.md) in one group.
Inspection grants no participation. A guest keeps a separate identity and
temporary progress across refreshes of one launch. It never inherits or
merges the owner's saves. A shared world can still record guest actions.

A [deployment](../src/platform/deployments.rs) runs one source game in one
group. Home uses the original app ID. Borrowed deployments reuse a persistent
ID per source game and host group, so [visits](private-groups.md#visits) and
[gifts](private-groups.md#gifts) preserve host progress separately from home.
A title, slug, author credit or group rename must never change those keys.
Access can expire while the deployment and its data remain.

### Visit cutoff

A launch binds to its grant. Returning later cannot revive it. Recheck access
on every API request and test revocation during active play, idle connections,
browser sleep and network loss. The adapters enforce different bounds.

| Path | Cutoff |
| --- | --- |
| Member, game, save, join and signaling APIs | Every request checks current authorization. |
| [Managed sockets](../src/portal/connections.rs) | Check authorization even when idle. Bound transport waits so a slow writer cannot keep revoked access indefinitely. |
| Borrowed process | Release demand and request shutdown on reconciliation. Allow the process to checkpoint during stop grace while refusing new traffic. |
| [Peer adapters](../sdk/v1/peers.js) | Require a live coordinator lease for sending and receiving. Stale responses cannot renew an expired lease. Both wall and monotonic clocks cover browser sleep. |
| [Web player](../web/game-player.js) | Check periodically and when returning to a visible tab. A server denial ends play and removes the frame. Time spent asleep alone does not end play. |
| [Infuser Play](../desktop/src/client.rs) | Recheck after downloading and before launch. Stop on denial or when the authorization window expires. |

Arbitrary modified adapters and standalone direct connections cannot be remotely
revoked by Infuser. Legacy direct-port server games are blocked from visits.
Peer adapters cannot erase content already downloaded.

## Database upgrades and rollback

Start with [identity migration](identity-operations.md) and
[rollback instructions](update-rollback.md). Pre-genesis writers cannot
serve migrated profiles. Check every enabled feature before choosing a rollback
binary, including separately installed workers and CLI tools.

- The catalog holds cold declarations. [Activity rows](../src/platform/activity.rs)
  keep heartbeat writes off large file inventories. A writable compatibility
  view and revision triggers cover older catalog writers and separate CLI
  processes. Invalidate caches across writers and check authorization against
  current state.
- SDK, runtime and intent declarations and URL aliases live outside the old
  catalog JSON so a compatible writer cannot erase them. An old binary still
  needs the routes to use them. A downgrade can lose a pending intent or
  restore launch-time warming. Never replay a lost join into a different room.
- [Checkpoint receipts](cloud-save-design.md) count toward the
  [storage budget](clubhouse-operations.md#cloud-save-capacity) after snapshot
  eviction. A receipt proves a commit outcome, not continued availability of
  the revision. Delete guest receipts with the launch. Rolling back code
  cannot undo a game's data migration.
- Keep title locks, consumed setup codes and audit records independent of
  catalog rewrites. [Deleting a hidden game](public-api.md#player-website)
  spans storage, assets and runtime resources. A pre-deletion snapshot can
  restore removed data. Check the recovery point before using it.

## Publication and runtime recovery

Bound body reads and blocking validation with admission held through completion,
even after disconnect. Serialize per game and commit shared disk accounting
atomically. Keep bulk file work outside gameplay coordination. Check behavior
[under load](developer-testing.md#publishing-and-recovery-under-load).

The published catalog wins if registration and activation diverge after a
crash. Reconcile the registration, stop mismatched attempts and confirm cleanup
before reclaiming a retired port. Never retire operator-configured games this
way. Preserve pending promotions. Each borrowed deployment drains independently
and protects its active build. Keep both halves of a release paired.

- [Precompression](../src/precompress.rs) is optional. Generated siblings are
  outside the catalog. Uploaded compressed files count as artifacts. Keep
  original bytes for range requests and when space is tight. Backfill must
  leave health checks responsive.
- [Managed Node packaging](../src/server_package.rs) separates registry
  downloads from offline installation and readiness checks. Keep untrusted
  builds away from the Docker socket, secrets and live data. Reclaim owned
  containers before releasing reservations. See [network setup](server-packaging-operations.md).
- Treat [publication captures](publication-capture.md) as untrusted inputs.
  Replay only into disposable storage with fresh credentials. Flag missing
  predecessors, gaps and uncertain requests.

## Chat and notifications

Resolve the [channel policy](../src/platform/channels.rs) in the transaction
that reads or mutates a message. Recheck for delivery, retries and attachments.
A visit grants access to the host channel after its admission cursor. Capture
that cursor atomically, keep it on extension and start fresh on readmission.
A visitor's home admin role grants no moderation rights at the host.

Keep message IDs stable through migration. Read cursors, visit boundaries,
tombstones and pending push deliveries depend on them. Legacy group writes
map to the default channel through a compatibility trigger. Explicit participant
channels are internal. Older servers cannot enforce their expiry, so review the
rollback boundary before exposing them. See [channel migration tests](developer-testing.md#chat-and-notifications).

Push uses a coalescing outbox and content-free alerts. Infuser cannot recall
an alert after provider handoff. Keep [chat credentials and payloads](chat-api.md)
separate from the game SDK. Screenshots are private references. Require a
successful game crop and a visible message or reaction for another profile
to read one. A reaction can retain an image beyond gallery eviction.

## Feedback delivery

[Private intake](../src/portal/feedback.rs) can be retried with the same
request ID and draft. Publishing to GitHub is different. Record the approved
content and attempt durably before issuing a POST. A lost response or crash
can leave a real public issue and an uncertain local entry. Never automatically
repost it. See [admin recovery](feedback.md#review-as-an-admin).

## Client updates

Keep the website version separate from the published game build. The Library
defers routine reloads during play, voice, editing or other interaction. The
player warns on a client change without interrupting play. Visit and session
endings take priority. The emergency `force_reload` generation can interrupt
all of these. Compare it with the loaded HTML, increase it only for emergencies
and keep the increased value in subsequent releases.

## Native run storage

Infuser Play holds its per-game install lock through verification, run preparation
and pruning. Warm launches verify once. Linux uses copy-on-write file clones where
available, with ordinary copies as the fallback. Avoid writable hardlinks.
Current and previous cache versions, plus versions needed by active runs, survive
pruning. Run markers identify the companion and game by PID and process start
identity, so parent death or PID reuse alone does not justify deleting files.

Known-dead runs and interrupted staging directories are reclaimed on later launches.
Legacy runs without markers, unreadable liveness, and a crash during the uncertain
spawn window are retained conservatively. These exceptions can require manual
cleanup. Keep personal and guest saves outside this pruning policy.

Keep companion updates independent of game manifests and server control.
The [launcher](../desktop/src/update.rs) checks the release digest and waits
for the new worker to acknowledge readiness. It stays alive for the Flatpak
sandbox. A failed worker must leave a verified fallback. A matching checksum
cannot establish who published the release. See [player updates](play-updates.md).
