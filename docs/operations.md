# Install and run Infuser

Audience: server operators.

Start here for a new host. Use templates from the same release as the binary;
keep your edited configuration outside the source checkout.

## Installation order

1. Install and start the controller using the commands below.
2. Follow [website setup](clubhouse-operations.md) for Caddy, Google login,
   invitations and the game-port firewall. Verify sign-in.
3. Enable [automatic binary updates](deployment.md). Its bootstrap creates
   `/opt/infuser/current`, used by the monitoring and backup instructions.
4. Add the game services you need: [TURN/PeerJS](relay-operations.md) and
   [managed Node servers](server-packaging-operations.md). Test a game launch
   for each hosting mode you enable.
5. Set up [monitoring and alert delivery](monitoring-operations.md). The updater
   keeps a one-release SQLite snapshot for
   [rolling back a bad update](update-rollback.md). The
   [full restic backup](backup-operations.md) stays optional until a destination
   is configured. Leave backup monitoring disabled until then.
6. Install [host maintenance](host-maintenance.md) after the update and backup
   units you intend to use. It coordinates their jobs with required reboots.

Existing installations should use the relevant guide's upgrade section, not
repeat account creation, secret generation or repository initialization.
Binary updates do not install new service units, routing or monitoring files.
For repeatable updates to those files and fixed Compose stacks, use
[Ansible host maintenance](ansible-operations.md) after the initial installation.

## Controller

Use a Linux host with Docker Engine, the Docker CLI, and working cgroup memory,
swap, CPU and PID limits. The controller checks those capabilities on startup.
Keep the host's resources above the configured game budget; startup requires at
least 1 GiB of RAM outside it.

Download `infuser-linux-amd64` for x86-64 or `infuser-linux-arm64` for aarch64 from
[one Infuser release](https://github.com/esper256/infuser/releases), along with its
`SHA256SUMS`. Verify the file with `sha256sum` against that same release. Save the
verified binary outside the extracted source archive. Download the source archive
from that tag for its
`deploy/` templates; no Rust compiler is needed. From the extracted archive:

```sh
sudo install -m 0755 /path/to/verified/infuser /usr/local/bin/infuser
sudo useradd --system --user-group --home-dir /var/lib/infuser infuser
sudo usermod -aG docker infuser
sudo install -d -o infuser -g infuser -m 0700 /var/lib/infuser
sudo install -d -o root -g infuser -m 0750 /etc/infuser
sudo install -o root -g infuser -m 0640 deploy/infuser.example.toml /etc/infuser/infuser.toml
infuser token | sudo tee /etc/infuser/control.secret >/dev/null
sudo chown root:infuser /etc/infuser/control.secret
sudo chmod 0640 /etc/infuser/control.secret
```

Edit the private config: domain, advertised host, budgets and game/site entries.
For managed Node games, enable the [Node hosting setup](server-packaging-operations.md).
Stage images manually only for other runtimes or the advanced image route.
Wake requests never perform
a network image pull or compile a game. This keeps launches predictable.

```sh
sudo -u infuser infuser init /etc/infuser/infuser.toml
sudo install -m 0644 deploy/infuser.service /etc/systemd/system/infuser.service
sudo systemctl daemon-reload
sudo systemctl enable --now infuser
```

The state directory contains credentials and must stay private.
Back up that directory together with named game data volumes. Restore matching
state before restarting; unknown managed containers cause startup to fail rather
than disappear from resource accounting. Restarting the controller leaves games
running. Do not run two controllers against one Docker daemon.

For operator-staged games, port allocation is stable, including sleeping apps. To change
or remove a server manifest, stop that app through the API, wait for cleanup,
restart the controller with the edited catalog, then regenerate/reload Caddy.
Game removal never deletes its persistent volume.
Published games use the publishing API instead; their updates do not require
editing the controller configuration or regenerating Caddy routes.

## Web hosting and Google login

Follow [website setup](clubhouse-operations.md) for the current Caddy,
Google OAuth, membership, and firewall setup. Use DNS for the main domain and a
wildcard beneath it. Published games run at the root of isolated game/build/guest
hostnames; no path rewriting or per-game DNS changes are needed. The production
Caddy template routes these hosts to the platform, which checks scoped launch
sessions. Website Google cookies must not be shared with game subdomains.

Keep certificate state persistent and DNS/OAuth secrets outside the checkout.
The platform pins each browser launch to its build. Missing assets return 404;
SPA fallback applies only to appropriate navigation requests. Large web files
also have gzip and Brotli copies beside the originals. Publishing writes them.
The first start after an upgrade writes any that are missing after `/healthz`
is already answering, one file at a time. Copies that publishing writes are not
separate catalog entries. An uploaded `.br` or `.gz` is a catalog file and
counts toward that build's 512 MiB limit and the installation content budget.
A copy that would cross the free-disk reserve is
skipped, and that file stays uncompressed.

The older `infuser render-caddy` command renders manually configured static sites
and server routes. It is not the installation path for the Library and publishing
platform; do not replace the platform Caddy template with its output.

## Network and storage

Expose 80/443 for the web. Only expose the configured game range for protocols
actually used by native games with admission authentication. Raw game sockets do
not inherit Google authentication. Keep port 7777 and the Docker socket private.
Docker installs its own firewall rules: check the host's Docker-aware filtering
and upstream firewall, not only an uncomplicated-firewall rule list.

Each server gets a separate Docker network, non-root UID, dropped capabilities,
read-only root, bounded temporary space/logs, and hard CPU/RAM/PID limits. These
limits keep accidents contained; agents do not get permission to choose arbitrary
host mounts, capabilities or Docker flags.

The free-disk threshold blocks **new starts**. It is not a disk quota: image caches
and persistent saves can still grow while games run. Monitor disk space and back
up worlds. Do not blindly prune game volumes. Images are staged and cleaned up by
the operator for staged-image games. Managed Node builds have bounded image
retention and remove unused images through the publishing API.

## Published artifact lifecycle

The optional storage lifecycle removes expired **unused build artifacts**, not
apps, game metadata, identities, cloud saves, unresolved save conflicts, or
persistent server worlds. Operator-staged images and volumes remain operator
owned. A published web/native/server pair is retired as one build.

The current and most recent distinct successful publication are retained. A
queued promotion is not a success. A live launch, queued native play handoff,
current shared deployment, pending promotion, active upload or server packaging
job prevents retirement; shared managed-image references and controller
reservations also prevent its removal. Older successful publications become
eligible after 24 hours without a retained reference. Drafts expire after seven
days without successful upload or packaging activity. On the first upgrade,
only the catalog's current publication is proven: other legacy artifacts start
a new seven-day discovery grace, rather than guessing publication history.
The previous-success guarantee becomes populated after a subsequent successful
publication; the first upgrade cannot identify an earlier successful legacy
build with certainty. Explicit publication and upload transactions record clocks
in a separate rollback-compatible SQLite table. Older binaries are not run
concurrently and do not maintain these clocks; after restoring an older
catalog, unknown history is again treated conservatively.

The scheduler runs once per minute. Age-based expiration proceeds at all disk
usage levels. Under pressure (projected logical utilization reaches 90%, an app
is at its build cap, or staging headroom narrows), the publisher also attempts
expired-artifact cleanup before creating a new build, at most once per ten
seconds. Individual file PUTs do not rescan the complete installation catalog. None of these paths
evicts a protected build. At the 12-build cap, creating a build can retire that app's
oldest already-removable build without waiting for the draft age or success grace,
in report mode as well as delete mode. An installation can
still return 507 when protected and in-grace builds fill the budget.

**Activation is deliberate.** The absence of `storage-cleanup.mode` in the
controller state directory disables automatic retirement. Set its contents to
`report` for an age-eligible candidate dry run (see the service journal;
final runtime/image guards still apply). Only after checking those candidates,
adopting the updated updater helper, enabling report mode, taking a verified rollback snapshot whose
private storage pins match the running release, and verifying a restorable,
matching content/catalog/world backup should an operator set it to `delete`.
See [rollback storage pins](update-rollback.md#automatic-storage-expiration). Set it to `off` or remove it to stop new automatic
retirements. An invalid mode fails closed. Older binaries ignore this marker,
so it does not make their strict TOML configuration unreadable. Check the
marker before starting a restored backup or enabling a rollback. Missing,
invalid or release-mismatched rollback pins block automatic deletion. The trial
release's probation marker also holds cleanup. Do not use an older manual
snapshot helper against the same running release after enabling deletion.
Catalog
retirement and a filesystem-cleanup intent commit together. A snapshot-pinned
unused catalog row can retire on schedule, but its paired artifact and managed
job bytes stay on disk until a newer verified snapshot no longer references
that build. This avoids permanently pinning every legacy row through repeated
snapshots. Turning expiration off/report-only also pauses previously queued
automatic physical deletion; explicit manual removal retries remain enabled.
Incomplete cleanup cannot erase a newly recreated build ID. The existing staging recovery
clears only owned upload/packaging work after prior workers are gone; managed
server packaging cleans its own orphaned jobs. Arbitrary untracked directories
or operator images are not blindly pruned.

### Tune storage from measurements

`content_budget_mb` is the logical sum of recorded web/native artifacts, managed
server source and app card art, **not** the current physical disk footprint.
The 512 MiB build cap is independent of this installation budget. For a large
game, allow the current and previous build, an incoming build, protected live
builds, and the 24-hour/grace-window overlap across games. A 2 GiB logical
budget can hold at most four 512 MiB builds before any other recorded content;
frequent large publications may need a measured higher budget, not indefinite
retention. The 12-build-per-app limit remains independent.

Report-only mode is an acceptance stage: it exercises the same upload
reservations, pressure checks and packaging/precompression admission floors
as delete mode, but does not automatically retire catalog rows or remove
automatic tombstones. Off mode retains the original admission floors. Verify
normal large publications and packaging during report mode before enabling
automatic deletion.

Use free space and allocated bytes on the actual host: check the controller
state filesystem, Docker root (from `docker info`), and backup staging filesystem
separately if they are different mounts. Include compressed siblings, two
maximum-size staged publisher files (128 MiB each), managed images and packaging
workspace, database/WAL, save/world growth, logs and backup staging/restoration
space. Do not add a logical content total to its already-counted physical
allocation. Set the publishing and managed image budgets only after measuring
these quantities and reserving room for the intended publishing rate.
Keep `disk_reserve_mb` sufficient for normal operational and backup growth.

In report or delete mode, the file uploader reserves not-yet-written staging bytes across concurrent
requests and checks the actual filesystem during staging. Compression is
serialized and keeps headroom for outstanding uploads. Card-art writes account
for outstanding staging too. Managed packaging preflights its separate
bounded state-side workspace and Docker working space; if both paths share a
device it budgets their combined peak plus publisher headroom. These are
admission checks and reservations for the controller's bounded publisher work,
not a hard host-wide quota. Docker, external backup processes, and running
worlds can race or grow independently; separate filesystem quotas
or dedicated capacity and bounded container storage are required for an
absolute host-wide reserve. No world or save is automatically deleted to meet
a storage threshold. Off mode uses the original admission floors and does not run pressure
cleanup. Report mode runs the same admission/pressure checks as delete, but
only reports candidates. Active modes coordinate ordinary explicit removal
with snapshot capture. Off-mode ordinary manual removal does not take the
storage snapshot lock; already-pending automatic physical retirement remains
paused in both off and report modes.

## Diagnosing game failures

Game agents can use their publishing connection to read [server diagnostics](server-diagnostics.md). They do not need the controller key or SSH access.

`journalctl -u infuser --since "15 minutes ago"` includes app/attempt lifecycle
transitions and packaging job IDs. Runtime reports live under
`STATE_DIR/runtime-diagnostics/APP.json`, with private file permissions. A capture
failure is logged but does not prevent container cleanup or hold CPU/RAM forever.
Use the [private publication archive](publication-capture.md) for importer problems;
it records publishing inputs, not game WebSocket traffic.
For proxy errors, inspect the Caddy container's error log as well
(`docker logs --since 15m CADDY_CONTAINER`). The publisher diagnostics API does not
collect Caddy or browser logs.

## Check the installation

For OS patch reboots and shared-service image updates, follow
[host maintenance](host-maintenance.md). This is separate from Infuser's binary
updater and preserves the same idle-maintenance admission rules.

Run `infuser check /etc/infuser/infuser.toml`, then check
`systemctl status infuser` and `curl --fail http://127.0.0.1:7777/healthz`.
The health endpoint confirms the daemon is running. Test a game separately.

References: [Docker limits](https://docs.docker.com/engine/containers/resource_constraints/),
[Docker port publishing](https://docs.docker.com/engine/network/port-publishing/),
[Porkbun wildcards](https://kb.porkbun.com/article/94-what-is-a-wildcard-dns-record),
[Caddy wildcard TLS](https://caddyserver.com/docs/caddyfile/patterns#wildcard-certificates),
[Google OAuth provider](https://oauth2-proxy.github.io/oauth2-proxy/configuration/providers/google/).

For browser errors and their matching server events, see [Read the private diagnostic timeline](client-diagnostics.md).
