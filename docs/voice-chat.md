# Voice chat

Audience: server operators.

For player controls see [Voice chat in the Library](library-chat.md#voice-chat).
The service is optional. Game authors do not integrate voice.

The Library owns the microphone and media connection. Only one tab per
profile can hold a connection. Switching profile or visit requires a new
join. Other tabs must never acquire the microphone automatically.

The non-guest web player can control the existing call. Keep the per-launch
voice token in the player shell, outside the game frame. The Library applies
changes and acknowledges them before the player displays the new state.
Game origins must never receive LiveKit credentials or microphone authority.
See [voice routes](../src/portal/voice.rs) and the [Library client](../web/voice.js).

## Install the optional service

Use LiveKit server **1.13.11** and the pinned image in
[service images](../deploy/services/compose.yaml). Its image includes ARM64.
Keep it running; rooms are created on demand and disappear when empty. Redis,
recording services and the LiveKit cloud service are not required.

1. Generate a dedicated random API key and at least 32 random secret characters.
   Keep a JSON file readable by the controller, with keys `api_key` and
   `api_secret`, under `/etc/infuser/voice/credentials.json`. Mode `0640`, owner
   `root:infuser`, is suitable. Never reuse the control token or TURN secret.
2. Make a **private** copy of [LiveKit configuration](../deploy/services/voice.example.yaml).
   Replace the public IP and key/secret with this installation's values. Store it
   at `/etc/infuser/voice/livekit.yaml`, readable by container UID 65532 only
   (or its assigned group), with no world access. Protect the parent directory.
3. Combine [service images](../deploy/services/compose.yaml) with a private copy of
   [voice Compose configuration](../deploy/services/voice.compose.example.yaml).
   Validate with `docker compose ... config --quiet`, then start **only** `livekit`.
   The example limits are a starting allocation, not a measured capacity guarantee.
4. Allow TCP 7881 and UDP 7882 through the cloud and host firewalls. Add them to
   Infuser's IP-admission rules when using that protection. They must not overlap
   allocated game ports or TURN. **Never publish API port 7880 beyond loopback.**
5. After installing a controller release that supports voice, add:

   ```toml
   [controller.voice]
   port = 7880
   key_file = "/etc/infuser/voice/credentials.json"
   ```

   Restart through idle maintenance. The toggle appears after reconciliation
   succeeds. An older controller rejects this new configuration; remove the voice
   section and stop the sidecar before rolling back to a release without voice.

The existing Caddy site routes `/voice/rtc` to Infuser. Do not add a public proxy
straight to LiveKit, including its validation or administrative endpoints.

Keep fixed-service changes under [Ansible host maintenance](ansible-operations.md):
add the two private configuration files as explicit `infuser_extra_files` entries,
select only `livekit` in its stack, and retain the private Compose override. The
tracked image participates in the existing dependency update lane. Config copies
must preserve their restrictive ownership; do not put credentials in inventory
tracked by Git. Review and apply the inventory during idle maintenance.

## Connectivity and operations

WebRTC normally uses UDP 7882, with TCP 7881 fallback. Restricted networks can
add TURN through LiveKit's `rtc.turn_servers` configuration. Treat that as an
explicit deployment choice: an existing game relay may deliberately deny access
to this host's private addresses. Do not weaken its private/metadata address deny
rules to make voice work. Test the selected relay path before claiming support.

Inspect the LiveKit container log and controller journal for failures. The
controller logs reconciliation failures without tokens. Do not enable access logs
that record `/voice/rtc` query strings: these contain bearer credentials. Service
health appears in the authenticated operator health response under `voice`.

Active voice calls appear in the update summary but do not delay automatic
updates. A restart disconnects voice, clears old
rooms before accepting new joins, and requires users to opt in again. Voice
membership is temporary, contains no saved audio, and needs no database migration
or backup. Monitor memory on the actual host before raising service allocations.

## Authorization boundary

Infuser grants access using the existing conversation/channel policy. The default
chat channel has one voice room; room identity is separate from private-group
identity so future channels need no token-format redesign. Inspection cannot join.
Visitor grants remain tied to the exact visit and end with it.

A browser gets a signed, microphone-only token for one opaque participant and room.
It cannot publish camera/screenshare/data tracks, administer rooms, change its
identity, or choose another room. The participant identity is newly generated on
every admission; reusing a request ID after leaving never revives an old token.

Every initial connection and reconnect passes through Infuser's gateway. Even a
LiveKit-refreshed token needs a live lease and current channel access. The sidecar's
control API is private, and only the gateway's two exact signaling paths are public.
Cookie and Infuser control credentials are never forwarded to the sidecar.

On game origins, `/_infuser/voice` and `/_infuser/voice/control` require the
player-shell HMAC token derived from a dedicated subkey (`infuser-player-voice-key-v1`),
blocking direct unauthenticated API calls from game code. Because the game iframe
and player shell share the isolated game origin (`frame-src 'self'`), same-origin
DOM access to the player shell (for example clicking header controls or reading the
open popover) is accepted for family-authored games; hosting untrusted games would
require moving the player shell to a separate origin or sandboxing the iframe.

The owning Library tab renews its lease about every 20 seconds and requests
renewal when it resumes or comes back online. It uses a monotonic clock so
adjusting the device clock cannot postpone renewal. A temporary sign-in service
failure rejects the request with 503. The tab tries again on its next poll.
After 90 seconds without renewal the lease expires, even if audio still flows.
Off revokes admission before asking LiveKit to remove the
participant. Reconciliation runs every two seconds, rechecks access, removes
unauthorized media participants, and deletes orphan rooms. Closing a WebSocket
alone is insufficient because media has its own transport.

If LiveKit's administrative API fails, Infuser blocks joins, reconnects and lease
renewals and retries removal. Established signaling connections can continue for
the remaining lease time. The gateway still checks access and expiry every two
seconds. If the service recovers in time, the next heartbeat renews the lease.
A network-partitioned sidecar can retain existing media until
removal succeeds or its own connection timeout fires; token expiry alone is not a
hard media cutoff. Keep both services on the same host/private network and include
this failure case in operational monitoring. See the
[developer acceptance journey](developer-testing.md#voice-chat) before rollout.
