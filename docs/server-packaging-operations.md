# Managed game hosting

## Node

Audience: server operators.

The operator stages each supported Node base once and puts its repository digest in
the private controller configuration. Game authors never perform this host step.
For example, pull `node:24-bookworm-slim` and inspect its `RepoDigests`; do not store
an unpinned tag in configuration. Node 22 is also supported when configured.

```toml
[controller.node_packaging]
images = { "24" = "node@sha256:REPLACE_WITH_STAGED_IMAGE_DIGEST" }
image_budget_mb = 2048
```

Upgrade the controller and apply the `X-Infuser-Upstream` routing in
[`deploy/Caddyfile.example`](../deploy/Caddyfile.example) before adding this table.
Strip client-supplied routing headers before forward authentication. Validate and
reload Caddy, run `infuser check`, then restart the controller.
The digest must identify a Linux image for the host architecture. The worker verifies
the actual Node major too. The controller service needs its existing Docker access;
Node is not installed on the host. Docker 25+ is needed for readiness probe intervals.

The existing CPU/RAM budget must accommodate a 768 MiB / 500 millicore packaging
reservation. Packaging waits for room in that budget. At least 2 GiB of temporary
working space must remain above the disk reserve. Source limits are 16 MiB per file and 128 MiB / 8,192 files per build.
The worker has 20 minutes to build in its 512 MiB work tmpfs. The publisher waits
up to 30 minutes for packaging. Registry downloads are bounded separately.
The image budget conservatively counts each retained image's reported size,
including shared base layers. Remove unused builds through the publisher API to
release their images; no global Docker prune is used. Keep this configuration guard
when rolling back: older binaries cannot safely manage unfinished source jobs.

npm's [offline and script settings](https://docs.npmjs.com/cli/using-npm/config/)
and Docker's [runtime isolation options](https://docs.docker.com/reference/cli/docker/container/run/)
describe these container settings.

## Opt in to Linux executable hosting

Leave the table below absent to keep executable publishing off. All readers
must understand isolated images before enabling the writer. Verify a backup
and restore including pinned bases. Use the same Linux architecture for
the test host, Infuser controller and Docker daemon. ARM64 advertises
`linux-arm64` and x86-64 advertises `linux-x86_64`. Each requires its own
trusted base and game binaries. On a disposable development host with
Docker, cgroup v2, GCC, jq, Chromium and the development [test dependencies](development.md),
run the certification journey with the same pinned base you intend to stage.

```sh
rustup target add "$(uname -m)-unknown-linux-musl" wasm32-unknown-unknown
cargo build --locked --example dedicated_fixture --bin infuser
bash examples/sun-vault/build.sh
INFUSER_EXECUTABLE_BASE=$(bash deploy/executable-base/build.sh)
export INFUSER_EXECUTABLE_BASE
node tests/hosted_duels.mjs
```

Use a separate Docker daemon for this rehearsal. It uses disposable
credentials, a loopback HTTPS proxy and simulated members. It publishes
Sun Vault, exercises Join Friend, queues a deliberately broken server and
rolls back to a compatible retained build. Stage the tested image by exact
local ID on the host. For example, run
`docker image save -o executable-base.tar "$INFUSER_EXECUTABLE_BASE"`
on the test machine, transfer the archive securely and run
`docker image load -i executable-base.tar` on the destination. Verify the
loaded ID matches the tested ID. Add the table to the private config and restart.

```toml
[controller.executable_packaging]
base_image = "sha256:REPLACE_WITH_TESTED_LOCAL_IMAGE_ID"
```

The image budget is shared with Node. If you set `image_budget_mb` on both,
use the same value. The worker checks the base and effective resource limits
before advertising this recipe. Check the controller logs and confirm the
[executable recipe and platform](dedicated-sessions.md#deploy-a-dedicated-server)
appear in publisher capabilities before asking authors to deploy. The single static executable can use up to
the 128 MiB source budget. Other files retain the 16 MiB limit.

HTTP 200 is sufficient for the disposable packaging probe. A new hosted
instance also has to register and submit its first authenticated session
snapshot before the startup deadline. Check `server-diagnostics` for failure
and backoff. To roll back, verify the previous game can read all current save
formats, then [republish the retained build](publishing-http.md) and verify
a fresh launch after backoff. Removing the configuration blocks new jobs
and leaves retained runnable images in place.

## Restoring a packaging queue

The snapshot lists runnable images in `images` and the exact base digests
referenced by sealed inputs and retained artifacts in `recipe_bases`.
Restore the image archive and re-stage required bases separately. Keep the
reader that understands every stored recipe when rolling back. This build can run packaged executable images with the session pipe guard.
Queued work with
an unavailable recipe stays sealed and reports `blocked` in the job response.
Other available recipes can run and host maintenance can proceed.

Executable containers run with Docker networking disabled, no host port
and no legacy server credential. Inside the container, use the supplied
`INFUSER_API_URL` for registration, reporting, control and admission. The
loopback gateway accepts one HTTP/1 request per connection with a bearer
token and a known content length. Retry registration during startup while
the controller attaches the gateway. The signed connection issuer remains
the public HTTPS origin. A separate pipe connects the WebSocket proxy to
port 8080 inside the same container. The host allows up to 32 simultaneous
executable gameplay pipes, including connections awaiting admission.
