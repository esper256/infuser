# Play offline with the SDK sandbox

Use this when you need to play past startup, inspect what the game saved or
reproduce an interrupted write. It works with target 1, preview v1 and older
Web games. Keep the game's actual [target](README.md#choose-the-target).

## First run

Use a [publisher](../publisher-install.md) with `infuser sdk sandbox --help`.
From a game project with `infuser.game.json`, build your export as usual, then run

```sh
infuser sdk sandbox .
```

Open the full URL printed in the terminal in Chromium. Choose **Play Web**.
Keep the controls open and play in the new window. The activity list shows
the player, endpoint and response status, including the first interactive
mark. The sandbox uses Infuser's own SDK, save handlers and disposable data.
No account, publishing credentials, Docker, Playwright or network connection
is needed for a browser game with local assets.

Only run trusted projects. Keep the URL private. The listener binds to
loopback, and the game runs on its
own random `.localhost` origin. Keep assets local. The sandbox blocks external
Web fetches. Local Node servers and Godot processes can still access files
and the network with your permissions.

- **New build or clean slate** — Stop with Ctrl+C and restart. The sandbox
  snapshots files at startup and discards its temporary directory on exit.
  Use a disposable browser profile to discard any browser storage as well.
- **Profile pictures** — In a Web game, River has `loot-raccoon`, Sky has
  `ember-raven` and Guest has `null`. Check both [portrait sizes and the
  initials fallback](api.md#profile-pictures).
- **Same player** — Launch River again without stopping the command. Cloud
  progress and SDK device settings follow River in this run. Each window has
  a separate browser origin. Choose Sky for an independent second player.
  Each Guest launch starts fresh.
- **New agent project** — Try `infuser sdk init lantern --engine web --target 1`
  in an empty directory, then `infuser sdk sandbox lantern`. For a fast
  noninteractive startup assertion use [sdk check](testing.md#exercise-startup-locally).

## Break a save and recover

Try [Moonhop](../../examples/moonhop/README.md) from the Infuser checkout.
There is no build step.

```sh
infuser sdk sandbox examples/moonhop
```

1. Choose **Fail save reads** under **Start with** and press **Play Web**.
   Expect Retry. No PUT to `saves/journey` should appear.
2. In the controls select **Normal** for that window. Click Retry in the game.
3. Choose **Save but lose replies**, focus the game and press **X Z Z X**.
   The game should report unconfirmed progress. The activity list shows
   **503** and **saved, reply lost**. Read the slot `journey` in the controls.
   It should contain `{"schema":1,"cleared":1}` at version 1.
4. Select **Normal** and retry. Lake 2 opens. Read again to verify the
   version is still 1. Reopen as River and check that Lake 2 loads.
5. With that game open, write `{"schema":1,"cleared":3}` to the same slot
   using **Write as another device**. Finish the current lake with the older
   window. Expect a conflict. Retry should keep the furthest crossing.

The controls bypass the simulated outage and use the real save validation
rules. For groups, edit the **whole files object** including any binary files
in their existing base64 envelopes. To seed a save before startup, launch
with failed reads, write the data, then restore service and retry.
Use **Reject writes before saving** to exercise a genuine outage instead
of a lost reply. Faults remain active through automatic retries and only
affect the selected launch. Restart with `--no-records` to test without
optional achievement and best storage.

## Pick the right launch

| Game | Local procedure |
| --- | --- |
| HTML, JavaScript, Vite, Unity, Bevy or another WebAssembly export | Game isolation follows the publisher in both sandbox and `sdk check --playtest`. Set `cross_origin_isolation: true` for shared memory. Godot and exports containing a `.pck` default to isolated. All others default to off. Serve the built directory containing `index.html`. Selection order is `--web-dir DIR`, `web_dir`, then `dist` for Vite or the project root. No build scripts run. Compressed Unity filenames use the hosted asset handler. |
| Godot Web | [Export Web](getting-started.md#try-a-working-game) first. For [Pearl Drift](../../examples/pearl-drift/README.md#play-offline), use `infuser sdk sandbox examples/pearl-drift --web-dir export`. Clear Sunlit Bay and read group `reef`. Expect `{"route.json":{"schema":1,"cleared":1}}`. |
| Native Godot or dual format | Use `infuser sdk sandbox . --godot` with the complete project, the standard Infuser autoload and Godot on PATH. Choose **Godot command** and run the printed command in a second terminal. If assets require importing, first append `--headless --import` to that command, then run it unchanged. A temporary project copy uses a loopback bootstrap for the add-on's native HTTP calls. If a Web export is present, use **Play Web** as the same player to check shared saves. |
| Peer-hosted WebRTC | Open River and Sky and create or join the same room in game. Local Infuser handles signaling and supplies a loopback TURN relay. For PeerJS also start a local PeerServer and pass `--peerjs-port 7780` (or its actual port). |
| Dedicated, persistent world or shared solo Node backend | Install the declared server's locked dependencies first. Pass `--node-server` to allow executing `server.entry` under local Node. The sandbox supplies the port, health checks, instance identity, connection API and WebSocket proxy. Open two players for a shared run. |
| Linux ARM64 or x86-64 executable with managed WebSocket sessions | Stage the [trusted base](#run-an-executable-server) and pass `--executable-server`. The sandbox assembles an isolated image and issues disposable credentials. |
| Existing backend using `/_infuser/server/` | Run the game server yourself on loopback. Use `--server-port PORT` for its HTTP and WebSocket traffic. Provide a successful GET at `server.health_path` (default `/healthz`). This path does not register managed sessions. |

For [PeerJS](../../examples/peerjs-fixture/README.md), stage the browser
files as described in the fixture. With its packages installed, run
`node services/peerjs/server.mjs` from the Infuser checkout in a second
terminal. For the [dedicated example](../../examples/dedicated-node/README.md)
prepare the project and dependencies once, then run the last command offline.

```sh
node examples/dedicated-node/prepare.mjs
npm ci --ignore-scripts --prefix .local/dedicated-sdk-project/server
infuser sdk sandbox .local/dedicated-sdk-project --node-server
```

## Run an executable server

Follow [Sun Vault](../../examples/sun-vault/README.md) to build a complete
two-seat card game, or use your own game.

Use Linux ARM64 or x86-64 with a local Docker Engine at `/var/run/docker.sock`,
cgroup v2 CPU, memory, swap and PID limits, and permission to use Docker.
Use a development engine separate from a running Infuser installation.
A live controller treats sandbox containers as untracked during recovery.
Only run trusted Web exports. The server can be written in any language
that produces a self-contained static Linux ELF executable.
The sandbox runs the native architecture of the development machine. For
publication, rebuild for the [destination platform](../dedicated-sessions.md#deploy-a-dedicated-server)
if it differs.

From a trusted Infuser checkout, build the guard once and keep its immutable
image ID in the same shell. Use a game with [managed sessions](../dedicated-sessions.md),
a built Web export and a separate private server directory.

```sh
rustup target add "$(uname -m)-unknown-linux-musl"
INFUSER_EXECUTABLE_BASE=$(bash deploy/executable-base/build.sh)
export INFUSER_EXECUTABLE_BASE
infuser sdk sandbox /path/to/game --executable-server
```

On ARM64, add these fields to the game's `infuser.game.json`. On x86-64,
set `platform` to `linux-x86_64` and supply an x86-64 binary.

```json
{
  "web_dir": "web",
  "server": {
    "runtime": "executable",
    "platform": "linux-arm64",
    "dir": "server-dist",
    "entry": "duel",
    "health_path": "/healthz"
  }
}
```

Provide HTTP 200 at the health path on `PORT` during the credential-free
readiness check. During live play, register when `INFUSER_INSTANCE_TOKEN`
is present. Use the provided `INFUSER_API_URL` and retry registration while
the local gateway starts. The container sees only its own loopback network.
Infuser copies the private bundle into a disposable image, checks the same
limits as hosted assembly and never executes the binary on the host.
If isolation checks fail, use a Docker engine that enforces those limits.

Ctrl+C or SIGTERM requests cleanup. Allow any in-flight assembly and
readiness check to finish. The sandbox removes the game container and
image while retaining the trusted base. Publishing still requires a host
that advertises the matching recipe.

## Drive it from an agent

Read the first stdout line as JSON. Its `url` includes the temporary control
key after `#`. This Node 24 example creates a player, seeds progress and
prints a URL for a browser. Set `SANDBOX_URL` to the full printed URL for a Moonhop run.
In Playwright open the returned URL, then interact through
`page.frameLocator('#game')`. For raw HTTP clients that cannot resolve
`*.localhost`, connect to 127.0.0.1 with the game's original Host header.

```js
const url = new URL(process.env.SANDBOX_URL);
async function control(action, fields = {}) {
  const r = await fetch(new URL('/control', url), {
    method: 'POST',
    headers: {'Content-Type':'application/json', 'X-Sandbox':url.hash.slice(1)},
    body: JSON.stringify({action, ...fields})
  });
  const value = await r.json();
  if (!r.ok) throw Error(value.error);
  return value;
}
const game = await control('launch', {player:'river'});
const slot = {id:game.id, slot:'journey'};
await control('save', {...slot, data:{schema:1, cleared:1}});
console.log(await control('read', slot), game.url);
```

| Action | Fields and result |
| --- | --- |
| `launch` | `player` is `river`, `sky` or `guest`. Optional `fault`. Returns `id` and `url`, or `id` and an argument array `argv` for `godot:true`. |
| `fault` | Supply `id` and `fault` of `startup` (context), `load`, `write`, `lost` or `none`. |
| `read`, `save` | Supply `id` and either `slot` or `group`. For `save` add `data` containing the slot value or group files. Returns the save API result. |
| `state` | Returns the manifest, available launch types, sessions and last 100 activity events. Heartbeats, input and routine peer polling are omitted. |

See the [automated journey](../../tests/sdk_sandbox_journey.mjs) for
assertions on recovery, binary checkpoints and conflicts. Stop the process
with SIGINT after closing your test windows.

## What still needs a hosted test

Verify the [player checklist](testing.md#play-through-the-requirements)
on the actual platform. The sandbox skips sign-in, upload, the hosted packaging queue,
Library UI and cross-device networking. Local servers use loopback HTTP
and WebSockets. Games hard-coding secure URLs or requiring custom server
images need their own test environment. Native source play exercises
GDScript and saves, without installing the desktop archive, invoking
Infuser Play or testing its pipe. Check real builds, devices and networks
before claiming support.
