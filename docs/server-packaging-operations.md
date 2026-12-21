# Enable managed Node hosting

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

## Restoring a packaging queue

The snapshot lists runnable images in `images` and the exact base digests
referenced by sealed inputs and retained artifacts in `recipe_bases`.
Restore the image archive and re-stage required bases separately. Keep the
reader that understands every stored recipe when rolling back. This build can run packaged executable images with the session pipe guard.
Production startup still leaves new executable jobs disabled. Queued work with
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
