# Remaining work

Use disposable games and accounts. Never replace a listed game's active
build to test an integration. Keep deployment details in private operator
records. Record the build, environment and observed results when closing a gap.

## Before declaring support

Follow the [SDK release gates](sdk-contract.md#proposed-10-release-gates).
The [SDK 1.0 plan](sdk-1-plan.md#evidence-needed-for-each-claim) separates
core requirements from platform and adapter certification. Run the
[compatibility checks](sdk-1-plan.md#continuous-compatibility-testing) on
isolated copies. A fixture alone cannot establish device support.

| Area | Missing evidence | How to test |
| --- | --- | --- |
| Visits | Real groups, repeat visits, isolated progress and revocation during play | [Visit tests](developer-testing.md#visits) |
| Dedicated Node | An independently authored game with real seat admission and recovery | [Dedicated example](developer-testing.md#dedicated-node-example) |
| PeerJS | An existing user's game with the adapter | [PeerJS tests](developer-testing.md#peerjs) |
| Godot web and WebRTC | Windows browsers, physical laptop sleep and full-duration TURN renewal | [Web example](developer-testing.md#godot-web-example) |
| Unity Web | Unity 6.3 LTS IL2CPP build, callbacks, stripping, saves, guests, relay and an existing game | [Unity checks](developer-testing.md#unity-web-foundation) |
| Infuser Play | Physical Windows installation, browser login handoff, cache and guest saves | [Windows checklist](developer-testing.md#windows-handoff-checklist) |

## Design before expanding

- Offer a Windows publisher executable and disposable hosted checks without
  requiring the contributor toolchain or an author's Google session.
- Require authenticated linking for additional sign-in providers. Preserve
  [profile ownership](architecture.md#identity-and-storage) regardless of email changes.
- Define audiences, moderation, expiry and notification policy for direct or
  temporary chats before exposing [internal channels](architecture.md#chat-and-notifications).
- For any new rename flow, preserve IDs, old links, credentials, active launches
  and visit progress. See [game URLs](game-urls.md).
- Evaluate more server recipes after independent Node acceptance. Native
  multiplayer needs its own study. Bevy remains paused.
- Pilot [awards and personal bests](sdk-1-plan.md#achievement-and-score-rules)
  with real storage, disposable beta records and unchanged compiled games.
- Prove the [Play pipe](sdk-1-plan.md#native-sdk-transport) for SDK requests
  on Windows and Linux. Keep gameplay on the game’s own connection.
- Use [load measurements](developer-testing.md#publishing-and-recovery-under-load)
  before replacing the catalog, authentication path or Docker client. Revisit
  resource and backup allocation when another project shares the host.
