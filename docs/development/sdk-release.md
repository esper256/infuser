# SDK release checks for Infuser maintainers

Use the [compatibility contract](../sdk-contract.md) when changing Infuser.
The [game author guide](../sdk/README.md) describes supported behavior.
The [design inventory](sdk-1-scope.md) records deferred features, exclusions
and the test matrix. Keep test procedures separate from claims of coverage.

## Acceptance and release

The most important test runs the exact game artifacts against two generations of the host. Rebuilding the game invalidates that test. Record SHA-256 digests and the versions of every engine and adapter used.

### The unchanged game test

1. On a disposable host accepting target 1 declarations, publish one race game with its web and native exports. Disable awards. Earn a medal and save. Confirm the response is unavailable, no platform award exists and the save succeeded.
2. Upgrade only the host. Restore on another supported device under the same player and deployment. Verify one durable record and no replayed notice. Repeat with an old save, two concurrent devices, a lost reply and a new live award.
3. Switch profiles, create a guest, test a private beta on web, visit a second group and revoke access. Check every boundary server-side. Confirm that an old game with no award call earns nothing automatically.
4. Disable the service and return to the previous compatible host. Verify startup, previous saves and retained awards on re-enable. An unsafe downgrade must be refused. Repeat with a copied SDK and the currently served module.

### Continuous compatibility testing

The host supplies JavaScript on every launch. Compare real builds as well as
fixtures to catch unexpected dependencies. The following are coverage
requirements. PR automation covers the fixtures. Private catalog replay
and physical devices need separate evidence.

- **Every PR** runs a representative set of frozen legacy, preview and target 1 fixtures against the candidate, including served and copied helpers.
- **Before a host release**, replay each active target 1 web build headlessly on an isolated test installation. Also exercise available older games against their own documented expectations. Use private copies of authorized artifacts, synthetic profiles and saves, fresh credentials, and blocked external traffic. Never run against live player accounts or publish private games as CI fixtures.
- **Periodically and before claiming support**, rerun physical device, installed engine, sleep, reconnection and extended multiplayer checks. The headless run cannot establish those claims.

Compare the same build digest, scenario and time budget on the previous compatible host and the candidate. Check context, any expected save load, the required target 1 interactive mark and absence of session errors. For games that require input before a transition, supply the recorded test action. Use `infuser sdk check . --offline --playtest` to inject a failed load and verify the game never overwrites that progress.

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

## Replaying the compatibility tests

- Run `bash tests/sdk_changeover.sh` with Node 24. It publishes a JavaScript
  fixture once, restarts the local server with both service configurations,
  checks the served file digest and restores a medal from the original save.
  It exercises a SQLite backup with reordered declaration keys and verifies
  that incompatible catalog writes fail. Each phase starts a new process
  using the same binary with different runtime settings. Test earlier
  release binaries separately before relying on a binary rollback.
- Run `python tests/godot_pipe_probe.py` on Linux with Godot 4.6.3 and its
  release templates. Stock Godot could read inherited stdin, but opening a
  separate inherited output descriptor as a file failed. The probe passes
  random names on stdin for two owner-only FIFOs, unlinks both on handshake,
  and exchanges length-prefixed frames independently of logs. It tests a
  1 MiB checkpoint, reversed replies, shutdown and oversized input. This is
  a transport experiment with a test parent.
- Run [the Linux export pair](../developer-testing.md#native-godot) for actual
  Play and browser calls, including a checkpoint round trip, award, best and guest.

Run the changeover script with `INFUSER_SDK_BROWSER=1` and the repository's
Playwright setup to include the Chromium player test under the server's CSP.
It generates a fresh Web starter, publishes it to the disposable server,
saves progress and confirms the next launch restores it.

## Linux Play binding

The Linux `pipe: 1` advertisement means the host understands the protocol.
Its status is `preview`. Keep production games on preview v1 across **all**
exports until the installed Flatpak is verified. For a disposable client-only
Godot project, copy the whole current
`addons/infuser` folder, set `sdk.target` to 1 and re-export Linux x86-64
and Web. Keep project setting overrides enabled. Use the [usual export
settings](../engines/godot-native.md#publish-web-and-infuser-play-together)
with only `native_linux` and `web_dir`. The publisher checks the host's
`sdk_contract.native` entry and marks the Linux archive with `sdk_pipe: 1`.
A previous export without the new adapter cannot perform the handshake.
A preview project still omits this field and uses the v1 launch file.

Play advertises `X-Infuser-Play-Sdk: pipe.v1` independently of `visits.v1`.
An old client gets an update notice before it can consume the request.
Play passes random pipe names and a single-use challenge on stdin. It removes
the two owner-only FIFO names at handshake. The hello carries the adapter revision in `adapter` independently of protocol `version`. The adapter checks the save
namespace before sending SDK calls. Each JSON message has a four-byte
little-endian length, a 2 MiB limit and a request ID. At most four operations
are in flight. A timeout or cancellation cannot prove a write failed.
Retain the same pending checkpoint for retry.

Play owns the launch credential, HTTPS validation, heartbeat and exit.
The game receives a filtered context. Use the same Godot calls for identity,
checkpoints, presence, intent, launch marks, awards and bests as on Web.
The pipe has no gameplay transport. Save separation still depends on trusted
native software. For a visit, Play requests a save near cutoff and a graceful close in the
last few seconds. Register `Infuser.on_request(kind, handler)` in Godot. The
adapter dispatches `pause`, `resume`, `save_now` and `closing`, passes through
the reason string, and answers unknown kinds with `unsupported`. The
handler takes reason and remaining milliseconds and returns the same status
as the browser handler. A deadline or revocation takes priority over any reply.
Installed Flatpak certification remains open. Windows stays on the preview SDK pending separate validation.

## Design history

The [original implementation plan](https://github.com/esper256/infuser/blob/ffe1f92393e6f101ab487e51cbfbb74a8564c353/docs/sdk-1-plan.md)
records the rationale and alternatives. Use the current contract and tests
for implementation changes. Retain the [scope decisions](sdk-1-scope.md)
when planning a new target.
