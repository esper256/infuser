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

## Deploy a dedicated server

Choose the build for the **Infuser host**. Players can use any supported
browser. The computer running the publisher can also have a different CPU.

1. [Fetch publisher capabilities](publishing-http.md#prepare-the-existing-game)
   with the game's credentials. Check the actual recipes before building.

   ```sh
   jq '.server_packaging.recipes[]?' .local/capabilities.json
   ```

   For a compiled server, look for `runtime: "executable"`, `version: 1`,
   `abi: "static-elf"` and the matching platform below. An installation
   can offer [Node](engines/node-server.md) alone. If the required recipe is
   missing, ask the operator to [enable hosting](server-packaging-operations.md#opt-in-to-linux-executable-hosting)
   before publishing.

   | Advertised platform | Static Linux binary | Rust build target |
   | --- | --- | --- |
   | `linux-arm64` | ARM64 (AArch64) | `aarch64-unknown-linux-musl` |
   | `linux-x86_64` | x86-64 (AMD64) | `x86_64-unknown-linux-musl` |

2. Build one static server for that platform in any language. Put it in
   a private directory alongside the browser export. Copy the advertised
   platform into `server.platform` in `infuser.game.json`. Set `server.entry`
   relative to `server.dir`. Keep the browser client in `web_dir` and
   declare managed sessions as described below.

   For Sun Vault, the [build script](../examples/sun-vault/build.sh) sets
   `server.platform` in `dist/infuser.game.json` for the selected target.
   Use `examples/sun-vault/dist` as the project directory for that example.
3. Test on matching Linux hardware with the [executable sandbox](sdk/sandbox.md#run-an-executable-server).
   The server must answer its HTTP health check without credentials and
   register and report sessions during play. [Sun Vault](../examples/sun-vault/README.md)
   includes both exports and the commands to build and play them.
4. From the game project run `infuser publish .local/GAME.credentials.json .`.
   The CLI checks the recipe and binary, uploads both exports and waits for
   packaging. Start multiplayer and join from a second profile to verify
   registration and play. Check [server diagnostics](server-diagnostics.md)
   if a healthy build fails to start.

## Two pairs of players, one server

Infuser runs one server per game deployment in a Library. Rooms share its CPU,
memory and connection budget. A borrowed deployment in another Library runs
separately. Consider a two-seat game like [Sun Vault](../examples/sun-vault/README.md).

1. The first player opens the title screen. Discovery and client-only solo play
   leave the server asleep. When the player chooses **Host**, call
   `sessions.connect({action:'create', activity:'multiplayer'})`. The SDK requests
   a lease (this launch's reservation on the server), waits for readiness and
   opens a socket for the server to admit.
2. A friend joins that exact room. The second player gets a separate lease and
   socket on the same process.
3. A second pair wants to play. With `policy: "multiple"`, one explicitly creates
   a second room and the other joins it. When all rooms are full, automatic
   matchmaking fails. With `shared`, everyone plays in one world
   and a full world means waiting for space.
4. The first pair leaves. Their clients disconnect and release their leases.
   The second room keeps running. After the last lease and any reconnect holds
   end, the idle countdown begins. New demand during that interval reuses the
   warm server. [Pending updates](#lifetime-and-updates) can retire it sooner.

In the `server` object of `infuser.game.json`, `startup_seconds` bounds the
wait for server readiness from the start of the instance (default 90).
`idle_seconds` controls how long an unused server stays warm (default 120).
[Sun Vault's recipe](../examples/sun-vault/infuser.game.json) sets it to 45.
Closing a tab can leave a lease or a reserved seat until expiry, so measure
idle time from the end of demand, even if the last socket closed earlier.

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
1 is allowed for a single-player-only server). That player limit is per room.

Read `(await Infuser.ready).capabilities.sessions` for the host's limits.
`max_sessions` bounds rooms per process (32). Across games, the host permits
`max_active_connections` (256), with `max_connections_per_launch` (4) per launch.
Isolated executable servers also share `max_isolated_connections` (32) across
the host, including pending WebSocket upgrades. At one socket per player that
allows at most 16 simultaneous two-player matches on an otherwise free host.
Older hosts can omit this field. These are ceilings, never a live count of free
seats. On `capacity_unavailable`, offer to try again later.

Games with browser-only single player can keep `solo_runtime: "client_only"`
alongside dedicated multiplayer. That mode uses no server or `sessions.connect()`;
only multiplayer enters the dedicated adapter. Do not move single-player gameplay
onto a server just to integrate multiplayer.

`server_connection` is optional: `/`, no subprotocol and 64 KiB are the defaults.
Use a fixed backend path without a query string and up to eight WebSocket
subprotocols. The SDK supplies the hosted URL. Keep the standalone URL separate.

`server_connection.max_message_bytes` limits each message (1 KiB–1 MiB, default
64 KiB). During admission and until the SDK replays early messages, the browser
also buffers at most **128 messages and `max_message_bytes` bytes in total**.
Text counts as UTF-8 bytes. Binary data counts at its byte length. If the
initial state is larger, wait for a client request sent after the game attaches
its handlers before sending the rest.

Exceeding either limit discards the entire early buffer and closes the socket
with application code `4009` and reason `message_overflow`. A pending
`sessions.connect()` rejects with `error.code === 'message_overflow'`. If it
already resolved, handle the socket's close event and offer to reconnect.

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
Options include `binaryType`, `signal` and `timeoutMs`. The default and maximum
connection wait is 105,000 ms, allowing 90 seconds for startup plus 15 seconds
for admission. The cold-start lease covers that same window with the default
settings. Increasing `startup_seconds` beyond 90 doesn't extend the client
deadline. Set a smaller `timeoutMs` for a shorter wait (minimum 1,000 ms).
Preserve `socket.infuser.lease_id` for release when leaving.

| Player choice | `sessions.connect()` options |
| --- | --- |
| Automatic matchmaking | `{activity:'multiplayer'}` — joins an existing joinable run; creates a run only if no multiplayer run exists |
| Single player | `{activity:'solo'}` |
| Play (co-op default, Play Solo unchecked) | `{action:'create',activity:'multiplayer'}` — requires `multiple` while another run exists |
| Join a displayed run | `{action:'join',target:{session_id,player_id}}` — player ID is optional |
| Resume this launch's disconnected run without cross-launch recovery | `{action:'resume',target:{session_id}}` |
| Reclaim a signed-in player's [reserved seat](#resume-from-a-new-browser-or-device) with recovery enabled | `{action:'recover',claim}` from `sessions.resumable()` |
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

### Loading, cancellation and leaving

For a fresh match, let the player cancel while the SDK waits. This example
assumes a single launch with no active connection or reserved seat. Disable
other join actions until cleanup finishes. Supply your own UI functions.

```js
async function hostMatch(cancelButton) {
  const controller = new AbortController();
  cancelButton.onclick = () => controller.abort();
  showLoading('Starting game…');
  try {
    const socket = await Infuser.sessions.connect({
      action: 'create', activity: 'multiplayer', signal: controller.signal
    });
    socket.onmessage = event => handleGameMessage(event.data);
    socket.onclose = () => showReconnectOrTitleScreen();
    return socket;
  } catch (error) {
    // An interrupted request may have acquired a lease before we got a socket.
    try {
      const state = await Infuser.runtime.status({signal: AbortSignal.timeout(5000)});
      if (state.session_id) await Infuser.runtime.release(state.session_id);
    } catch {
      showTitle('Could not confirm leaving. The startup lease will expire.');
      return null;
    }
    showTitle(error.code === 'cancelled' ? '' : error.message);
    return null;
  } finally {
    cancelButton.onclick = null;
    hideLoading();
  }
}
```

For a deliberate exit, detach the reconnect handler and release the matching
lease even if the disconnect request fails.

```js
socket.onclose = null;
try {
  await Infuser.sessions.disconnect(socket);
} finally {
  await Infuser.runtime.release(socket.infuser.lease_id);
}
```

On unexpected loss, preserve the seat while offering resume. Never apply fresh
match cleanup to a retry that still needs its lease. See [Sun Vault's client](../examples/sun-vault/web/game.js)
for the full recovery and release flow.

Releasing a lease preserves the browser launch and cloud saves. Keep heartbeating
while the player is still in the game. Closing with WebSocket code 1000 releases
the seat. By default an unexpected disconnect holds it for up to 30 seconds
for the same launch. Cross-launch recovery is opt-in. Signing out ends personal
web launches started by that Library session. Disabling membership or moving private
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

For [table portraits](sdk/api.md#profile-pictures), send just the verified
`name`, `player_id` and `avatar` to other seated players. Node exposes
`identity.avatar` and Rust exposes `seat.player.avatar` (`Option<String>`).
Guests and players with initials have no preset. Older hosts can omit the field.
Keep launch IDs, connection IDs and the signed proof private.

`identity` includes opaque `player_id`, display `name`, `avatar`, `guest`, `launch_id`,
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

## Credit a player after a disconnect

If the server decides who won, report the outcome from the server. This works
even if the winner closes the tab before the last turn resolves. Declare the
[achievement and best IDs](sdk/api.md#records) on the
target 1 build. Keep the result function from each successful attach in your
own seat state. Replace it on resume and discard it on release.

In Node, capture `reportResult` in `attach(socket, { reportResult })`. Later,
when your rules determine the winner, use that seat's function.

```js
const outcome = await winner.reportResult({
  achievements: ['first_lantern'],
  bests: { lanterns: 42 }
});
```

In Rust, keep a clone of the attached `Sender` through `suspend`. Run the request
outside the synchronous game callback and handle the result in your game.

```rust
let player = winner.output.clone();
tokio::spawn(async move {
    match player.report_result(&["first_lantern"], &[("lanterns", 42)]).await {
        Ok(true) => {}  // recorded
        Ok(false) => {} // optional service unavailable
        Err(_) => eprintln!("Could not confirm this round's result"),
    }
});
```

Report promptly, before ending the session. After an interruption the window
is at most 30 seconds, or the remaining held-seat window with recovery
(up to five minutes). An explicit leave, sign-out, lost access, released seat
or retired server ends eligibility. An outage can still lose an unconfirmed
result. There is no persistent delivery queue. Retrying the same batch is safe.
Achievements unlock once and bests only improve. This does not save game state.

The coordinator advertises `results_v1: true` on registration when records are
enabled for a target 1 catalog. Older coordinators and guests yield
`{status:"unavailable"}` in Node and `Ok(false)` in Rust. Other adapters can
`PUT /api/server/v1/connections/ID/result` with the scoped server token and the
JSON above. Include one or both fields, at least one item, up to 8 KiB total.
Infuser takes the player and rules from the admitted connection and build.
The batch commits atomically and replies only `{"status":"recorded"}`.
Unknown IDs or invalid values reject the whole batch. It shares the launch
rate limit. No player selector, save access, beta writes or record reads.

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
  Connection limits return HTTP 429 with `capacity_unavailable` at preparation or
  upgrade. After an upgrade rejection, read the code from the attempt below.
- `GET .../ID` returns state, admitted session and a typed error outside the
  WebSocket handshake. `DELETE .../ID` cancels it. A consumed ID cannot open again.
- `GET .../ID/socket` upgrades exactly once. The SDK supplies the declared protocols.

Server routes use the provided instance credential for registration, then its
short-lived scoped bearer token: `POST /api/server/v1/register`,
`PUT /api/server/v1/sessions`, `POST /api/server/v1/connections/ID/admission`,
optional `PUT /api/server/v1/connections/ID/result`, and `GET /api/server/v1/control`. The Node and Rust adapters handle these calls, sequence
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
