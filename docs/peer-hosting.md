# Peer-hosted web games (experimental)

Audience: game authors and their agents.

This browser JSON-message adapter is tested with Three.js/Vite. The game owns
its title screen. For co-op, Play hosts a fresh room with up to eight browser
peers, including the host. Other players can host their own rooms at the same
time. An unchecked Play Solo option lets the player choose a local run.
This transport remains a preview independently of the SDK 1.0 core.

Existing PeerJS games can use the [PeerJS adapter](peerjs.md) instead of replacing
their DataConnection message handling with this JSON helper. Both share the same
session, presence, Join friend, and mandatory relay rules. Declare the adapter
explicitly; their signaling protocols and message framing are not interchangeable.

For co-op with local solo play and Library Join Friend, declare these fields in
`infuser.game.json` and handle the [launch intent](launch-intents.md) at startup:

```json
{
  "sdk": {
    "major": 1,
    "api_major": 1,
    "required_capabilities": ["peers.webrtc.v1", "peers.rooms.v1"]
  },
  "play_modes": ["solo", "multiplayer"],
  "solo_runtime": "client_only",
  "launch_intents": ["join_friend"],
  "multiplayer": {
    "mode": "peer_hosted",
    "transport": "webrtc",
    "max_players": 4,
    "join_policy": "anytime",
    "direct_connect": "optional",
    "relay_fallback": "required"
  }
}
```

No game Docker image is needed. Publish with the normal CLI, without `--solo`.
Publishing capabilities report whether the installation has configured TURN.
`direct_connect: optional` permits optimization; TURN support remains mandatory.
Games control who can join with `room.setJoinable(boolean)`. For
`between_rounds`, close joining during the round and reopen between rounds.
This does not remove existing players. See [presence and
joinability](presence.md) for title-screen discovery and safe targeted joins.

```js
import { peers } from '/_infuser/sdk/v1.js';
const room = await peers.create({
  relayOnly: false, // Normal play: allow direct paths, retain TURN fallback.
  joinable: false, // Keep new players out until the host's game state is ready.
  onState(state) { /* state.peers, state.connected, state.role */ },
  onMessage(from, data) { /* validate game messages before applying */ },
  onEnd(reason) { /* stop simulation and offer a return to the title screen */ }
});
if (room.role === 'host') await room.setJoinable(true);
// Inside the game loop, after validating messages:
if (room.role === 'host') room.broadcast({ type: 'snapshot', tick: 1 });
else room.send(room.hostId, { type: 'input', x: 0, z: 1 });

// When the player leaves multiplayer:
room.close();
```

Normal peer-hosted play prefers LAN host candidates, then direct public-address
paths, then TURN. ICE prioritizes and checks candidate pairs; it does not impose
three long sequential timeouts, and the selected working path depends on the
browser and network. UPnP is not required. SDK major 1 defaults to allowing direct
paths; the legacy SDK retains its old default. `direct_connect: disabled` in the
published manifest still enforces relay-only behavior, regardless of the client
option. Use `relayOnly: true` for a relay test with an authorized player session, and check the
selected pair is relay/relay with traffic in both directions.

The [Godot web adapter](engines/godot-web.md) uses the same coordinator, the same
2–8 player cap, and the same relay. Godot owns its `WebRTCMultiplayerPeer`
channels and RPCs. Members connect only to the host, and Godot's server relay
forwards gameplay through that hop, including TURN. The JSON messaging API
below describes the browser helper, not Godot's wire protocol.

To join a room from `snapshot.peer_sessions`, pass the selected room’s `id` as `sessionId`
to `peers.join()`. This must fail if that session ended or stopped accepting
players; it never appoints a replacement host. A new session uses `joinable` only
on creation. A member or a repeated join cannot change the host's admission policy.
`peers.create()` opens its room by default. Older integrations using untargeted
`peers.join()` keep automatic matchmaking. If they omit `joinable`, the host
must explicitly open admission before the room appears as joinable.

Messages are JSON, limited to 64 KiB, over an ordered reliable DataChannel.
`send` returns false when disconnected or congested: games should keep their
latest state and try again, rather than queue every missed frame. The SDK does
not provide reliable application-level acknowledgments, rollback, anti-cheat,
simulation, save ownership, or host migration. The game must validate inputs,
check player/host roles, and tolerate reconnects. Avoid sending secrets to peers.

Brief signaling failures retain the current session while its coordinator lease
is valid. The host rebuilds failed peer links inside that same session; games
should send their latest authoritative snapshot when a member reconnects. Once
the lease expires, `close()` is called, or the host departs, the room is terminal:
late negotiation results and obsolete channel events cannot revive it. `onEnd`
fires once. Return to the title screen so the player can host again or choose a live room. A channel
closing during `send()` returns false rather than throwing into the game loop.

The controller handles authenticated HTTP signaling only; game traffic flows
through WebRTC. Host/member edges form a star. Each connection is bound to a
verified game launch and a unique session ID (called an `epoch` in the peer API). HTTP signaling queues are
bounded, replay until acknowledged, and reject unrelated launches. TURN
credentials expire after an hour; the SDK refreshes them and rebuilds host
connections every 20 minutes. Guest players receive separate identities.

The SDK stops sending and accepting packets when its 25-second coordinator
lease lapses. The server removes an unresponsive host at 30 seconds, ending the
session for everyone. A controller restart waits 30 seconds before appointing a
new host so old browser sessions cannot keep hosting. Closing the host ends the session;
refresh/rejoin starts a new one. No seamless host migration is promised. Browser
background throttling can slow a browser-hosted simulation; games should surface
host connection status and allow leaving/rejoining.

A publish during an active peer session queues the new build. When the last room
ends, the controller promotes it; already-open old clients must reopen before
starting another multiplayer session. Single-player saves are unchanged.

## Connection status and admin diagnostics

Players see a small connection symbol in the existing title bar when the path
word is hidden. While that word is showing, it takes the symbol's place, so the
two are not drawn together. Neither overlays the game, opens a dialog, or
changes fullscreen. A green connection means the peer links are connected; it
does not claim that device rendering or the game's simulation is fast. Games
should not add numeric network overlays to the normal player experience.

The same bar shows one word for how this match is reaching the other players.
It uses the same size and color as the Guest tag. Infuser chooses the word.
The browser does not report the path, and the word is visible to everyone.

- **Server** — this player is connected to a dedicated session through `sessions.connect()`.
- **Relayed** — Infuser's relay is forwarding this player's game traffic.
- **STUN** — Infuser has seen a STUN check for this player and is not forwarding the game.
- **LAN** — Infuser is not on the path. Solo play shows this word, including while the installation still uses coturn.

A host playing with several other people sees a count of those people, for example `1 relayed, 3 STUN`. Relayed is listed first so a narrow bar still shows it. A relay allocation that is open but not carrying game packets does not count as Relayed. STUN checks alone do not. While the installation still uses coturn, a peer room hides the word and the connection symbol shows instead. Dedicated sessions can still say Server.

Two people on the same LAN still show STUN when their browsers complete a STUN check, which they do even for a direct game. A player who loaded the page over IPv6 can show LAN, because the relay's record of that check is the IPv4 address it saw.
