# SDK versions and capability negotiation

[Game author guide](sdk/README.md) · [Requirements](sdk/requirements.md) ·
[API](sdk/api.md) · [Upgrade guide](sdk-upgrades.md)

## Support

[Choose a target](sdk/README.md#choose-the-target) for the complete export
using this host's publishing policy. The manifest schema, SDK version and
host build version are independent.

| Game manifest | Browser entry point | After launch |
| --- | --- | --- |
| No `sdk` | `/_infuser/sdk.js` | Legacy behavior |
| `"sdk":{"major":1,"api_major":1}` | `/_infuser/sdk/v1.js` | Preview v1 |
| `"sdk":{"target":1}` | `/_infuser/sdk/v1.js` | Stable SDK 1.0, API major 1 |

Check `GET /api/publisher/capabilities`. Every host accepting target 1 advertises
`sdk_contract.status: "stable"` and the supported target/major pairs. Policy
controls `recommended_target` and `required_target` independently of stability.
Read `sdk_contract.eligibility` at version 1. Its `supported` list includes
`original`, `browser_wasm` and `managed_sessions` on current hosts. A
`required_target_scope` of `web_v1` with `required_target: 1` covers those
three categories. The last requires a validated on-demand `sessions`
declaration with `sessions.v1` and `connections.websocket.v1`. This includes
server-backed solo, multiplayer and mixed modes. Native, peer-hosted and
older proxy integrations remain outside the requirement.

A `required_target_scope` of `original` limits
the original requirement to solo client-only Web exports without native files,
excluding Wasm without a Godot pack. For this historical rule Wasm means a
file ending in `.wasm`, `.wasm.gz`, `.wasm.br` or `.wasm.unityweb` and a pack
means a `.pck` file. An older host with no eligibility object applies that
same original requirement. Only offer the expanded recommendation on hosts
advertising it.

The older publisher field `sdk.status` remains `preview`. After `ready`, JavaScript
`version.status` and the launch's `capabilities.sdk.status` are `stable` for
target 1 and `preview` for untargeted v1. Use the launch manifest's
`sdk.target` to identify the game's behavior. Check capabilities separately
before calling optional services. An old host missing the contract cannot
retain target 1. When the active game already has a target, the publisher
checks `sdk_contract.active_target` and stops before upload if the project
loses or lowers that target. The server also checks at activation, including
queued updates. For an intentional rollback see [HTTP publishing](publishing-http.md#sdk-rollback).

## Required and optional features

Use the publisher's `sdk.capabilities` list to check required capabilities.
The host rejects unavailable requirements, unknown SDK majors and unsupported
API majors with HTTP 422. Checks run at submission, promotion and launch.
Declaring a capability cannot replace the game's save groups, topology or
launch intent declarations. No major is substituted automatically.

For optional features, check the current launch with `sdk.supports(name)`
after `ready`. For example, `sdk_contract.definitions` may accept private
record definitions even while `sdk.supports('achievements.v1')` returns
false. See [records](sdk/api.md#records).

For a peer-hosted game with independent rooms, require `peers.rooms.v1` plus
the adapter capability (`peers.webrtc.v1` for the built-in transport or
`peers.peerjs.v1` for PeerJS). All require TURN. Peer-hosted WebRTC rooms admit
2–8 players, including the host. `multiplayer.max_players` chooses the cap
inside that range. A full room reports reason `full`, and a leave frees the
seat. PeerJS also requires the private PeerServer service. Older servers may
advertise WebRTC without independent rooms.

## Wire routing

The v1 SDK uses `/_infuser/api/v1` followed by the existing feature route:
`/context`, `/heartbeat`, `/saves/SLOT`, `/cloud/v1/groups/GROUP`, `/runtime/v1`,
`/presence/v1`, `/launch-intent/v1/consume`, `/connections/v1/...`, and `/peers/...`. Feature-specific
`v1` components remain explicit; they are independent of SDK packaging.
Authentication, origins, save ownership, guest isolation, readiness and error
semantics are unchanged. Context, declared checkpoints, runtime sessions,
presence and launch intents retain their existing response shapes.

Unknown versioned routes return 404. See the [HTTP reference](public-api.md#game-sdk-and-saves).
