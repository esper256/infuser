# Dedicated multiplayer sessions

Audience: game authors and their agents.

Use this with the Node or executable hosting recipe during [step 2 of the agent guide](agents.md#choose-the-integration).
It connects the game's existing room logic to Infuser's players and Join Friend.
After integration, return to [Explicit play modes](agents.md#explicit-play-modes)
and continue through saves, presentation, publication, and handoff.

The version 1 server protocol is independent of the browser SDK target and server language. The reference adapters use [Node `ws`](../sdk/server/hosting.mjs) and [Rust](../sdk/server-rust/README.md). One managed process can host
one shared multiplayer run or several explicitly created runs. Infuser handles
verified player identity, discovery, cold start and connection lifetime. The game
keeps its room rules, simulation, saves and text/binary gameplay messages.

Check that the installation advertises both `sessions.v1` and
`connections.websocket.v1` in `sdk.capabilities`. Older builds and their routes
keep working. Other transports need their own adapter; this is not Socket.IO,
WebRTC, raw TCP or UDP support.

## Declare the game's behavior

Follow [target selection](sdk/README.md#choose-the-target). When the host
offers `managed_sessions` and recommends target 1, merge the following
into the [Node recipe](engines/node-server.md) or a [static executable
project](../examples/sun-vault/README.md). Preserve existing paths and
subprotocols. A preview game can retain its major pair until upgraded.

```json
{
  "server_start": "on_demand",
  "sessions": {"policy": "multiple", "max_players_per_session": 8},
  "server_connection": {"path": "/", "protocols": [], "max_message_bytes": 65536},
  "launch_intents": ["join_friend"],
  "sdk": {"target": 1, "required_capabilities": ["sessions.v1", "connections.websocket.v1", "presence.v1", "launch_intents.v1"]}
}
```

For server-backed solo only, omit `multiplayer`, `launch_intents` and
`launch_intents.v1`. Set `max_players_per_session` for your game.
[Sun Vault](../examples/sun-vault/infuser.game.json) uses two seats.
Preserve the other required SDK capabilities. `shared` allows one multiplayer
session per game. Choose `multiple` for co-op games where each host starts a
fresh room. Use `shared` for a game designed around a single shared world.
Both allow independent server-backed single-player runs. Declare `solo_runtime:
"shared_server"` if single player is supported by this path. The existing
`multiplayer.max_players` must match `max_players_per_session` (2–256 for multiplayer;
1 is allowed for a single-player-only server). Capacity
is per gameplay session, not the total server process. The effective process and
connection limits come from `capabilities.sessions`; show capacity errors and
never try to bypass them with a second container.

Games with browser-only single player can keep `solo_runtime: "client_only"`
alongside dedicated multiplayer. That mode uses no server or `sessions.connect()`;
only multiplayer enters the dedicated adapter. Do not move single-player gameplay
onto a server just to integrate multiplayer.

`server_connection` is optional: `/`, no subprotocol and 64 KiB are the defaults.
Use a fixed backend path and up to eight WebSocket subprotocols; no query string.
The configured maximum message size may be 1 KiB–1 MiB; smaller messages are allowed.
These fields apply to the hosted transport, not the
standalone server's public URL. SDK configuration supplies the hosted URL.

## Browser: enter a run

Keep the existing title screen. Use the [optional helper](../sdk/optional.js) to
choose the hosted integration only when the Infuser player launched the game.
An invalid hosted launch is an error, not a reason to switch to public matchmaking.

```js
const socket = await Infuser.sessions.connect({action: 'create', activity: 'multiplayer'});
socket.onmessage = event => handleGameMessage(event.data);
socket.onclose = () => showReconnectOrTitleScreen();
const sessionId = socket.infuser.session.id;
```

This warms the backend, requests admission, and returns an ordinary WebSocket
**after the game server accepts the player**. Early welcome frames are delivered
after the awaiting caller attaches handlers. Existing gameplay framing stays intact.
Options include `binaryType`, `signal` and `timeoutMs` (default 60 seconds, maximum
90). Preserve `socket.infuser.lease_id` for explicit release when returning to the
title screen. Failed startup has a bounded lease even if the caller disappears.

| Player choice | `sessions.connect()` options |
| --- | --- |
| Automatic matchmaking | `{activity:'multiplayer'}` — joins an existing joinable run; creates a run only if no multiplayer run exists |
| Single player | `{activity:'solo'}` |
| Play (co-op default, Play Solo unchecked) | `{action:'create',activity:'multiplayer'}` — requires `multiple` while another run exists |
| Join a displayed run | `{action:'join',target:{session_id,player_id}}` — player ID is optional |
| Resume this launch's disconnected run | `{action:'resume',target:{session_id}}` |
| Launcher Join Friend | `{intent:(await Infuser.launchIntent.consume()).intent}` — only when an intent was returned |

If multiplayer runs exist but none can accept this player, automatic matchmaking
fails visibly. It does not create another run. A separate run requires the
explicit `create` action and the game's policy must allow it.

An exact join or resume never creates a replacement world. Catch `error.code`:
`session_ended`, `session_full`, `friend_left`, `session_unavailable`,
`server_draining`, `capacity_unavailable`, `resume_expired`, `already_connected`,
`session_exists` or `admission_rejected`. Infrastructure failures also have codes
such as `backend_unavailable`, `connection_timeout` and `connection_lost`.
Refresh the choices and let the player decide. Do not retry as an untargeted join.

To leave deliberately:

```js
await Infuser.sessions.disconnect(socket);
await Infuser.runtime.release(socket.infuser.lease_id);
```

This preserves the browser launch and cloud saves. Keep heartbeating while the
player is still in the game. Closing with WebSocket code 1000 releases the game
seat. By default an unexpected disconnect holds a seat for up to 30 seconds. A fresh launch
cannot resume another launch's reservation. Signing out ends personal web
launches started by that Library session. Disabling membership or moving private
groups still ends access. Background tabs can stay connected without relying on JavaScript timers.

## Show match rules before joining

A game can advertise a small set of public rules on each multiplayer session.
The server chooses the values. The host advertises supported versions through
`limits.discovery_versions` at registration. The browser can read the same
list at `(await Infuser.ready).capabilities.sessions.discovery_versions`.
This is optional with `sessions.v1`. Keep your label and existing handshake.
No additional manifest requirement or extra network request is needed.

```js
// Add this option to createInfuserServer on Node.
discovery: room => ({
  format: 'trio', revision: 1, match_type: 'duel', clock_seconds: 60
})
```

On Rust implement [Game::discovery](../examples/sun-vault/src/main.rs) and
return `Some(Discovery { format: "trio".into(), revision: 1,
match_type: "duel".into(), clock_seconds: 60 })`. The default omits details.
Both adapters add the version and send details with admission and room reports
only when the host advertises support. Other server languages can send the
same optional `discovery` object with `"version": 1`.

| Field | Meaning and limits |
| --- | --- |
| `format` | Rules or deck format identifier |
| `revision` | Game catalog revision from 1 to 4,294,967,295 |
| `match_type` | Game-defined mode identifier, such as `duel` or `practice` |
| `clock_seconds` | Time allowed per turn in whole seconds from 1 to 86,400, or 0 for untimed |

Both identifiers are 1–32 ASCII characters. Start with a lowercase letter,
then use lowercase letters, digits, underscores or hyphens. Only those four
fields and the version are accepted. Never include hands, private deck choices,
live deadlines or player identifiers. Send an updated label for readers that
cannot use these fields.

```js
for (const room of (await Infuser.presence.get()).sessions) {
  if (!room.joinable) continue;
  const info = room.discovery;
  const label = info?.version === 1
    ? `${room.label} · ${info.format} · ${info.clock_seconds || 'untimed'}`
    : room.label;
  offerJoin(room.id, label);
}
```

Treat labels as text. A listing can be stale. Validate the current rules,
revision, clock and submitted deck on the server at join even if discovery
matched. [Sun Vault](../examples/sun-vault/web/game.js) shows the full flow.

## Resume from a new browser or device

For a long online match add `sessions.recovery.v1` to
`sdk.required_capabilities` alongside both managed-session capabilities. Ship a
current [Node helper](../sdk/server/hosting.mjs) or [Rust adapter](../sdk/server-rust/)
in the **same build**. Keep one online match per browser launch. Another tab
with its own launch can play another match. [Sun Vault](../examples/sun-vault/web/game.js)
uses this flow for signed-in players, including after a reload.

```js
await Infuser.ready;
if (Infuser.supports('sessions.recovery.v1')) {
  const choices = await Infuser.sessions.resumable();
  for (const {session_id, label, until} of choices) {
    showResumeButton(label, new Date(until * 1000), async () => {
      // Refresh on click. Claims last at most 30 seconds and stay in memory.
      const seats = await Infuser.sessions.resumable();
      const match = seats.find(s => s.session_id === session_id);
      if (!match) return refreshMenu();
      try {
        const ws = await Infuser.sessions.connect({action:'recover', claim:match.claim});
        attachGameHandlers(ws);
      } catch (error) {
        showReconnectError(error.code);
      }
    });
  }
}
```

The private list can take a server report to catch up after disconnection.
Offer a refresh. Listing and recovering never start a game server. Skip
`runtime.acquire()` for recovery. Release unrelated ordinary leases first.
A claim belongs to one launch and one seat. Requesting a new list replaces
unused claims. Each claim allows one attempt, including an idempotent retry
of that attempt. If interrupted, refresh the list within the original deadline.
Never log claims or include them in presence, URLs or saves.

An interrupted seat counts against capacity for **at most five minutes**.
The original match clock continues. On attach send the latest private view,
remaining time and outstanding decision. Use the stable seat for game state
and discard old socket callbacks. Return false from Rust `Game::can_resume`
or Node's synchronous reservation `canResume()` to forfeit a disconnected
seat early. Clean leave, expiry, revocation and process loss end recovery.
Controller restart discards private reservations. For guests and builds without
the capability keep using the launch-bound 30-second `resume` flow.

### Recovery protocol for other server languages

- Registration advertises `recovery_seconds: 300` for an opted-in build.
  Send a private top-level `seats` object in **every** snapshot, including the
  empty initial report before admitting a player. Omit it for legacy builds.
- For each verified non-guest proof map the signed `seat_id` (32 lowercase
  hex digits) to zero while active or to the absolute Unix expiry in seconds
  while disconnected. Never extend a deadline on retry. Remove released
  seats. Process `release_seats` in the response to retire invalid holds.
- A recovery proof uses `action: "resume"`, the original room and seat,
  the same player, and a fresh connection ID. Verify the full instance scope,
  reject an active seat or concurrent handoff, and rebind on successful
  admission. A failed handoff cannot restart the clock. Guest proofs never
  contain a seat ID.
- Browser HTTP clients use authenticated `GET /_infuser/api/v1/connections/v1/resumable`
  and send only `{"claim":"…"}` in the usual attempt PUT. The connected
  result returns the replacement `lease_id`. A missing or expired claim yields
  `resume_expired`. No private seat IDs appear in the public room directory.

## Rust executable servers

The [optional Rust adapter](../sdk/server-rust/README.md) implements this
same v1 protocol for the executable sandbox. Its [two-seat example](../sdk/server-rust/examples/echo.rs)
shows how the game accepts a player, handles frames and frees a reservation.
Use the browser session calls above with either adapter. Follow
[Sun Vault](../examples/sun-vault/README.md) for a complete browser game,
shared Rust rules, private hands, saved decks and exact joins.

## Node: reserve, attach, release

Copy [hosting.mjs](../sdk/server/hosting.mjs) and
[connection.mjs](../sdk/server/connection.mjs) together into the server source.
They use Node built-ins; the game supplies its existing `ws` dependency. The
publisher packages these files with the game. There is no global SDK install.

```js
import {WebSocketServer} from 'ws';
import {createInfuserServer, AdmissionError, sessionId} from './infuser/hosting.mjs';

const sockets = new WebSocketServer({noServer: true, maxPayload: 65536});
const hosting = createInfuserServer({
  server: httpServer,
  sockets,
  sessions: () => listRoomDescriptors(),
  admit: async ({identity, request, signal}) => {
    // Select/create exactly the requested room and reserve its seat atomically.
    // Throw new AdmissionError('session_full') etc. on refusal.
    const seat = await reserveSeat(request, identity.player_id, signal);
    return {
      session: seat.room.descriptor,
      attach: (socket, {identity, resumed}) => seat.attach(socket, identity, resumed),
      suspend: () => seat.pauseInput(),
      release: reason => seat.release(reason)
    };
  },
  onControl: state => showServerUpdatePending(state.state === 'draining')
});
if (!hosting) installStandaloneUpgradeHandler(httpServer, sockets);
```

The sketch uses game-owned functions. A complete runnable example is
[Dedicated Server Lab](../examples/dedicated-node/README.md). Each descriptor is
`{id,label,activity,joinable,max_players}`. Generate a new `sessionId()` for each
run; never reuse an ended run's ID. Use `solo` or `multiplayer` as the activity.
Only multiplayer runs should be joinable. Use a printable, nonblank label of at most 80 characters. Keep private game data out of labels.

`identity` includes opaque `player_id`, display `name`, `guest`, `launch_id`,
`connection_id`, `app_id`, `build_id`, `instance_id` and `group_id`. Use the verified
identity supplied to the callback; do not accept an identity from gameplay JSON.
Guests have separate identities. Never use a display name as an account/save key.

The helper serializes admissions. Your callback must reserve a seat before it
returns, respect its abort signal, and finish within four seconds. `attach` may
run again on resume. Replace the old socket without creating another player.
Finish attachment within four seconds. Neither callback should await a
queued helper method such as `hosting.report()`, which runs after admission.
`release` must free that reservation even if attachment never happened. Do not
leave a new empty room behind after a rejected reservation. Other game-specific
entry paths must use the same atomic seat accounting.

Reports are full snapshots, sent every ten seconds and after admission or departure.
The helper supplies verified connection handles; games do not report player IDs or
spoof Library presence. Omit a room from `sessions()` once it ends, or call
`hosting.endSession(id)` to close its connections and release its reservations.
Change descriptors and call `hosting.report()` for immediate joinability updates.
Call `hosting.close()` during shutdown. Errors go to `onError` (console by default).

## Lifetime and updates

Infuser provides process credentials and refreshes short-lived server access tokens
through the helper. Nothing secret goes into the public web export. No publishing
credential belongs in a running game server. Standalone mode is selected only
when hosted configuration is absent; incomplete hosted configuration fails.

Discovery and server reports do not keep a container awake. An acquisition gets
a bounded startup lease; authenticated live sockets renew demand. Returning to
the title screen must release demand. Disappeared clients expire, and reports
older than 45 seconds cease to advertise sessions. A controller restart closes
transports; the helper registers again, reports current rooms and accepts an
explicit resume while its reservation still exists. Longer outages end the run
unless the game has its own persistent recovery mechanism.

A published update queues behind the active client/server pair. The helper sees
`draining`; new runs and joins are rejected, existing runs and bounded resumes
continue. On an unexpected disconnect Infuser protects the original launch's
30-second reconnect window even on hosts with short leases. During drain,
repeating `runtime.acquire()` only checks an existing lease. A successful
connection resumes renewal. When runs finish and the server stops, Infuser activates the update.
An old title screen must reopen from the Library to use the new backend. Do not
make a gameplay session immortal merely because a title-screen tab remains open.

## HTTP contract and debugging

These routes define the version 1 managed WebSocket protocol.

Browser attempts use the game launch cookie and exact game origin:

- `GET /_infuser/api/v1/connections/v1` supplies coordinator epoch and connection settings.
- `PUT /_infuser/api/v1/connections/v1/ID` prepares a request. ID is the epoch plus
  32 random lowercase hex characters. Retry the same ID and body after a lost response.
- `GET .../ID` returns state, admitted session and a typed error outside the
  WebSocket handshake. `DELETE .../ID` cancels it. A consumed ID cannot open again.
- `GET .../ID/socket` upgrades exactly once. The SDK supplies the declared protocols.

Server routes use the provided instance credential for registration, then its
short-lived scoped bearer token: `POST /api/server/v1/register`,
`PUT /api/server/v1/sessions`, `POST /api/server/v1/connections/ID/admission`,
and `GET /api/server/v1/control`. The Node helper owns these calls, sequence
numbers, coordinator changes and credential refresh. Reports cannot authorize a
new player; admission is tied to an existing verified connection attempt.

For adapter authors, the JSON contract is:

1. Register with `Authorization: Bearer INFUSER_INSTANCE_TOKEN` and
   `{"app_id":"APP","instance_id":"INSTANCE"}`. The response contains `token`,
   `expires_at` (Unix seconds), `scope`, `coordinator`, `sessions` (the manifest
   declaration), `connection`, `limits` and `draining`. Scope has `app_id`, `build_id`,
   `instance_id`, `group_id` and `exp`, plus optional `deployment_id` for a borrowed
   visit deployment. `app_id` always identifies the original game. Infuser supplies
   `INFUSER_GAME_ID` unchanged and `INFUSER_DEPLOYMENT_ID` for the running deployment.
   Each deployment has its own process, volume, admissions and session directory;
   store world data in the supplied persistent directory. Never use an app ID or
   title alone to identify a world outside that directory. The server helper
   already registers with the correct instance; games need no visit-specific
   connection logic. Treat both credentials as opaque. The token
   lasts 120 seconds; register again before expiry or once after a 401.
2. Send snapshots with `Authorization: Bearer TOKEN`:

   ```json
   {
     "coordinator": "REGISTRATION_COORDINATOR",
     "seq": 42,
     "sessions": [{
       "id": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
       "label": "Depth 3",
       "activity": "multiplayer",
       "joinable": true,
       "max_players": 8,
       "connections": ["VERIFIED_CONNECTION_ID"]
     }]
   }
   ```

   Sequence numbers are positive integers up to JavaScript's safe-integer limit.
   Increase them for each snapshot; retry the same body after a lost response.
   The result is `{accepted,seq,coordinator}`. Old/equal sequences return
   `accepted:false` and the latest sequence without renewing report freshness.
   `coordinator_restarted` means register again and send a new full snapshot with
   sequence 1. Omitted sessions end; their IDs cannot be reused in that process.
   Unknown/retired connection handles are ignored; a known connection cannot move
   to a room to which it was never admitted. The body limit is 128 KiB.
3. Before accepting the WebSocket upgrade, POST either
   `{"session":{"id":"...","label":"Depth 3","activity":"multiplayer","joinable":true,"max_players":8}}`
   or `{"error":"session_full"}` to that verified connection's admission route.
   The descriptor omits `connections`. The result is `{"accepted":true}`;
   identical retries succeed, conflicting results fail with 409. Success means
   Infuser accepted this admission decision; transport establishment still follows.
   Reserve the seat first and release it if admission or attachment fails.
4. Poll control about every ten seconds. It returns
   `{coordinator,instance_id,state,pending_build,reconnect_grace_seconds}`.
   `state` is `running`, `draining` or `stopping`. This is a current-state snapshot,
   not a consumable event queue; no cursor or acknowledgement is required.
   A retired process receives 401 and must not register as a newer instance.

The upgrade carries `X-Infuser-Connection`, an Ed25519 compact signed proof.
Its header is `{"alg":"EdDSA","typ":"infuser-connection+jwt","v":1}`. Verify
the signature with the base64url public key from `INFUSER_CONNECTION_PUBLIC_KEY`,
the installation issuer from `INFUSER_CONNECTION_ISSUER`, audience
`infuser-server-connection`, your app/instance, `iat`, `exp` and single use of
`connection_id`. Proofs last at most 60 seconds. The signed payload contains the
identity fields listed above and `request:{action,activity,target}`; target has
`session_id` and optional `player_id`. Keep gameplay bodies out of identity checks.
Before game code sees a connection, match the proof's `app_id`, `group_id`,
`build_id`, `instance_id` and optional `deployment_id` against the scope returned by
registration. A home deployment omits the deployment ID in both. A borrowed
deployment must match exactly. Reject expired, incomplete or replayed proofs.
The low-level Node signature verifier alone has no registration context.
Use the hosting helper for these checks.

### Adapter behavior

- Allow four seconds for a game to reserve a seat. The gateway bounds the
  whole upstream WebSocket handshake to ten seconds. On cancellation or
  failed attachment release the reservation exactly once, including a late
  callback. A lost admission response can be retried with the same ID and
  identical body. Never run game admission twice.
- For an exact join, keep the requested room accepting the reserved player
  until the admission response. A missing friend, closed room or full table
  ends this attempt. Never substitute a new room. Only then attach the socket
  and report any change to joinability.
- Renew the 120-second token with 30 seconds to spare. On a changed coordinator
  register and send a fresh complete snapshot. A stale token or coordinator
  cannot grant a new seat. Stop serving retired instances.
- Handle WebSocket ping and pong even when players send no turns. Normal close
  (1000) releases the seat. After an interruption retain it for at most 30
  seconds for the same launch and session unless [recovery](#resume-from-a-new-browser-or-device) was negotiated. Discard it after expiry or process loss.
- Treat new optional fields as additive. An incompatible change requires a
  negotiated capability or a new protocol version. Hosted games can keep
  shipping their original v1 helper.

Use [publisher diagnostics](server-diagnostics.md) for process logs, startup/crash
details and recent attempts. Agent publication checks do not require Google login;
follow [the publishing verification guidance](agents.md#publish-and-verify).
