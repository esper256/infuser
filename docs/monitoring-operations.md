# Host monitoring

Audience: server operators.

Infuser exports current health to Prometheus. Grafana OSS supplies charts, alert
rules, notification policies and silences. The website's **Operator tools → Host health**
view is available only to installation operators, not group admins or players.

## Install

First complete [controller and updater setup](operations.md#installation-order),
which creates `/opt/infuser/current`. The daemon must provide `/v1/operations`;
do not enable recovery against an older daemon. For an existing monitoring
installation, read [the upgrade notes](#upgrading-an-existing-installation)
before copying files.

1. Copy `deploy/operations.example.toml` to `/etc/infuser/operations.toml`. Adjust
   shared container names and paths. Leave `backup_work_dir` commented until
   [backups](backup-operations.md) are configured.
2. Install the collector timer and prepare the metrics directory. It runs the
   activated release as a separate process, so it understands the current
   configuration even when the daemon is unavailable:

   ```sh
   sudo install -d -m 0755 /var/lib/infuser-monitor/textfile
   sudo install -m 0644 deploy/infuser-health.service deploy/infuser-health.timer /etc/systemd/system/
   sudo systemctl daemon-reload
   sudo /opt/infuser/current/infuser doctor /etc/infuser/operations.toml
   sudo systemctl enable --now infuser-health.timer
   ```

3. Copy `deploy/monitoring/` into private installation configuration, for example
   `/etc/infuser/monitoring/`. In its `targets.json`, set the website URL:

   ```json
   [{"targets":["https://games.example.com/"],"labels":{"service":"infuser"}}]
   ```

4. Create a private password file for Grafana, readable by its container user
   (UID 472). Set `GRAFANA_ADMIN_PASSWORD_FILE` to its absolute path. Do not use
   your Google password. Check and start the Compose stack:

   ```sh
   sudo --preserve-env=GRAFANA_ADMIN_PASSWORD_FILE docker compose \
     --project-name infuser-monitoring -f /etc/infuser/monitoring/compose.yaml config --quiet
   sudo --preserve-env=GRAFANA_ADMIN_PASSWORD_FILE docker compose \
     --project-name infuser-monitoring -f /etc/infuser/monitoring/compose.yaml up -d
   ```

All listeners bind loopback. No cloud firewall changes or public Grafana route
are needed. From your computer, use `ssh -N -L 3000:127.0.0.1:3000 YOUR_HOST`, then
open `http://127.0.0.1:3000` and sign in as `admin` with the file's password.

Copying `deploy/monitoring/` installs every file under `dashboards/`. The Infuser
folder has Overview, Activity, Relay, Storage, Updates, and Website pages. The
Host folder has Host and Monitoring pages. Ansible's owned file list names each
of those dashboard files, so a fresh apply installs them too. Activity shows
whether sessions, voice, chat, sign-in, publishing, cloud saves, and house
calls are moving. Those series are installation-wide counts, not names.

Configure delivery below to install the eight health rules and optional heartbeat
from `alert-rules.json`.
Starting the stack alone does not enable outside notifications. Grafana history
is not part of the game backup.

## Phone notifications and outage detection

Grafana sends problem and recovery notifications to an ntfy topic. A separate
heartbeat goes to Healthchecks.io every minute. If the VM or monitoring pipeline
stops sending, Healthchecks alerts independently of the VM.

1. Subscribe to a private topic in the ntfy phone app and allow notifications.
   Generate an unpredictable topic name, for example with `openssl rand -hex 24`.
   An unreserved topic is accessible to anyone with its name; keep the URL
   private. A reserved/authenticated topic can use a bearer token instead.
2. Create a Healthchecks check with **Period 1 minute**, **Grace Time 4 minutes**.
   Keep email enabled as an independent fallback. Its ntfy integration can also
   send outages to the same phone topic. Copy its ping URL, not an account API key.
3. Copy `deploy/monitoring/notifications.example.json` into a root-only directory
   outside the checkout, such as `/etc/infuser/monitoring-private/notifications.json`.
   Replace `webhook_url` with your topic URL followed by `?template=grafana`.
   Set `heartbeat_url` to the check's ping URL. Leave `webhook_bearer_token` empty
   unless your destination requires it. Restrict the directory to mode 0700 and
   the file to 0600. Never commit this file or the rendered output.
4. Render and install the private provisioning file; the renderer requires Bash
   and jq and makes no network requests:

   ```sh
   sudo bash deploy/monitoring/render-notifications.sh \
     /etc/infuser/monitoring-private/notifications.json \
     /etc/infuser/monitoring-private/rendered-notifications.json
   sudo install -o 472 -g 0 -m 0400 \
     /etc/infuser/monitoring-private/rendered-notifications.json \
     /etc/infuser/monitoring/provisioning/alerting/notifications.json
   ```

5. Restart only Grafana using the same Compose command and password-file setting
   as installation, with `restart grafana` instead of `up -d`.
6. In Grafana **Alerting → Contact points**, test **infuser-operator**. Confirm
   receipt on the phone. In Healthchecks, confirm recurring pings and a healthy
   check. Test its notification integration too; provider acceptance alone does
   not prove the phone has notifications enabled.

The generated rules select their contact points directly. The renderer does not
provision or reset Grafana's shared notification policy tree, so other projects
can manage their own routing without an Infuser update replacing it.
Edit the private input and render again to change destinations; provisioned
settings are managed by files. Preserve those files in your private host backup.
An empty `heartbeat_url` disables the watchdog rule, leaving ordinary alerts.

## Upgrading an existing installation

Compare the release templates with your installed configuration. Preserve private
`targets.json`, credentials, other projects' scrape files and dashboard providers.
Back up the installed files and export Grafana's notification policy tree before
making changes.
Validate the combined Prometheus configuration before reloading it, using
`/usr/local/libexec/infuser-prometheus-reload`. A changed Compose mount requires
recreating the affected service; a binary update does not apply these files.
Copy updated dashboard files into the installed monitoring directory and restart
Grafana. Ansible apply copies every dashboard file in its owned list and
recreates Grafana when one of them changes.

### One-time migration from the original dedicated monitoring setup

Skip this section if project labels, the Host/Infuser folders and direct alert
contacts are already installed. Copy the current `prometheus.yml`, `compose.yaml`
and inactive `scrape.d/` example into your private configuration, preserving any
local additions. Recreate only Prometheus with the installation Compose command
and `up -d --no-deps --force-recreate prometheus`. This adds project labels and
the scrape-directory mount.

The new generated `notifications.json` includes the health
rules as well as contacts: remove the old deployed `alerting/infuser.json` after
rendering, so the same rules are not provisioned twice. Keep all unrelated files.
Install the new dashboard subdirectories/provider file too; dashboard UIDs and
the existing Prometheus datasource UID remain stable.

Removing a policy from its provisioning file does not undo the already installed
policy. If the old tree contains only Infuser's default route and watchdog route,
reset that legacy tree once through Grafana's provisioning API after the new
direct notification routes are active. If the tree also contains another
project's routing, preserve it and migrate deliberately; never reset it blindly.
Future Infuser provisioning must not include `policies` or `resetPolicies`.

## Adding another project

Use the existing Prometheus/Grafana installation. Put a unique scrape job in
`scrape.d/PROJECT.yml`, following `project.yml.example`, and label its targets
`project: PROJECT`. Keep the built-in job names `host`, `prometheus`, `grafana`
and `website` reserved. Infuser's website job always receives `project: infuser`;
its application metrics keep the `infuser_` prefix, receive `project="infuser"`,
and are read only from the host collector job. Standard `node_*` host metrics
receive `project="host"` and are shared, not copied for each project. Host memory,
disk and core scrape alerts remain in the Host folder.

Validate and reload with `/usr/local/libexec/infuser-prometheus-reload`. That
helper runs `promtool check config /etc/prometheus/prometheus.yml` inside the
Prometheus container, then `docker exec infuser-monitoring-prometheus-1 kill -HUP 1`.
Do not use `docker kill` to send `SIGHUP`: Docker can treat that as a manual
stop, so the container's `unless-stopped` restart policy leaves Prometheus down
after a host reboot. Ansible installs the helper from `deploy/prometheus-reload.sh`.
For a manual install, copy that file to `/usr/local/libexec/infuser-prometheus-reload`
with mode 0755. The scrape-directory mount allows new jobs without recreating
the container.
The original `targets.json` remains the Infuser website list. For another site's
HTTPS check, create a separate blackbox scrape job with its own project label.

Add dashboards through a uniquely named provider under `provisioning/dashboards/`
and its own directory under `dashboards/`, using that project's folder and unique
dashboard/rule UIDs. Reload Grafana provisioning after adding providers or rules.
Other projects can select their own contacts directly or use the shared policy
tree. The existing `infuser-operator` contact receives only the explicitly routed
Infuser and host checks; its historical name does not make it a global default.
No extra Grafana or Prometheus process, public port, or Infuser Google login is
needed. Project labels organize metrics; they are not a security boundary.

Problems are grouped, with a 45-second initial delay, subsequent changes at
five-minute intervals, and reminders every four hours. Recovery messages are
enabled. Payloads contain operational check names and summaries, not player
names, chat, saves or raw logs.

The **Monitoring heartbeat** rule is intentionally always firing while scrapes
and the collector are healthy. It goes only to Healthchecks, never to the phone
topic. Missing data or query errors stop it; resolved messages are disabled so a
failure cannot masquerade as a successful ping. Do not silence this rule.

## What is checked

- API, database and lifecycle-loop responsiveness; Docker and shared services.
- Installed daemon limits, restart activity, failed deployment and long deferral.
- Available disk, application storage categories, host memory and CPU.
- Last restore-verified backup and failures, when backups are enabled.
- A failed pre-update database snapshot, once the updater has attempted one.
- Website response, HTTPS certificate expiry, failed scrapes and stale collector.
- Embedded relay path time, jitter, stalls, active allocations, and bytes.
  These are installation-wide. They do not name players, games, or addresses.
  Per-player detail stays on Admin → Network diagnostics.
- Active peer rooms and dedicated sessions, dedicated server phases, voice
  rooms and participants, PeerJS and dedicated WebSockets, members online,
  sign-in checks, chat sends, publish and upload results, cloud save writes,
  and house-call delivery. The updater phase, last check time, and activation
  and rollback totals are on the Updates page.
- The daemon rewrites `activity.prom` about once a minute, on its own timer,
  and stamps `infuser_activity_timestamp_seconds`. The status request does not
  wait for that write. The collector copies the file on the same pass as the
  relay textfiles only when that stamp is present and under three minutes old.
  After a rollback, an older daemon leaves the file stale and the collector
  skips it. `infuser_activity_fresh` is 1 when the file was copied and 0 when
  it was left out. Counters reset when the daemon restarts. Activation and
  rollback totals live in the deploy-outcome log and are not reset by that
  restart.

Persistent failures alert after a short grace period. Missing collector data is
an alert, not a successful check. Backup staging is explicitly reported; a long
maintenance window has its own alert. No account names, saves, chat content or
game titles appear in metrics. Counts and disk categories are bounded.

The independent collector can restart a running but unresponsive daemon after
three failed checks, at most once per five minutes. It does not restart while a
backup is staging, when Docker is unavailable, or when the daemon is deliberately
stopped. Set `recover_unresponsive_daemon = false` for observation only. Systemd
handles crashed processes; `PartOf=docker.service` restarts Infuser when Docker
is restarted. Binary upgrades do not update installed service units.

The included stack caps memory and CPU, limits container logs, and retains seven
days of metrics with a 1 GB TSDB block target. The WAL and current head need extra
space, so that target is not a disk quota. Monitor actual use on your host. Do not
add Loki or a second Alertmanager unless you need their extra capabilities.

## Relay metrics in Explore

The collector copies `turn-client.prom` and `turn-relay.prom` from the state
directory into the textfile the existing host job already scrapes. Open
Grafana Explore against the Infuser Prometheus datasource. Useful queries:

```promql
histogram_quantile(0.95, sum by (le, path) (rate(infuser_path_rtt_ms_bucket[5m])))
histogram_quantile(0.95, sum by (le, leg) (rate(infuser_turn_leg_rtt_ms_bucket[5m])))
histogram_quantile(0.95, sum by (le) (rate(infuser_turn_jitter_ms_bucket[5m])))
sum(rate(infuser_turn_stalls_total[5m]))
infuser_turn_allocations
sum by (direction) (rate(infuser_turn_bytes_total[5m]))
```

`path` is `relay`, `stun`, or `lan` from the browser's selected pair.
`leg="client"` is the time from the relay forwarding a peer's consent check to
the player until that player's reply is sent back: the relay-to-player network
round trip plus browser processing. The relay does not answer the check.
`leg="peer"` is the same measurement for a check the relay forwards out until
the reply arrives. When both players use the relay, that mostly reflects the
other player's path. Neither line is time spent inside the relay. The Infuser
dashboard folder includes a Relay page with the same series. Heatmaps under
those charts show the relay, stun, and lan player-path distributions, plus each
consent-check leg and the jitter distribution. That page also charts TCP round
trip, application packet rates, packets dropped on the relay ports because the
peer was not permitted or the address is blocked, and failures to save the
relay's own `turn.fingerprint` file at startup. Dropped packets are not refused
allocations, and the fingerprint count is not a STUN fingerprint failure. No
query should group by a username, peer id, or address.

The collector keeps a current report, not an incident database. The separate
stable binary used for backup recovery is described in the backup guide; the
health collector follows `/opt/infuser/current/infuser` automatically. Reinstall
the health unit when upgrading from an older unit that used the stable binary.

## Responding to an alert

- **Dependency or website:** open **Operator tools → Host health** for the failing check
  and suggested action. If the website is unavailable, inspect
  `journalctl -u infuser-health -u infuser --since '15 minutes ago'` over SSH,
  then the affected container's logs. Check Caddy and DNS for HTTPS failures.
- **Collector or monitoring target:** check `systemctl status infuser-health.timer
  infuser-health.service` and the monitoring Compose services. A failed collector
  can mean configuration drift; it does not necessarily mean games have stopped.
- **Disk, memory or certificate:** inspect actual filesystem use, container
  memory and Caddy renewal logs. Do not prune game volumes or saves to free space.
- **Long backup staging:** inspect the backup unit, staging space and maintenance
  status. Its stop hook should resume Infuser after a failure. Avoid force-starting
  games while a backup is still copying their state.
- **Pre-update snapshot:** inspect `infuser-update.service` and
  `/var/lib/infuser-updater/rollback`. Updates stay on the current release until
  a new snapshot verifies. Restore with the updater's rollback command only
  after `rollback-verify` succeeds.
- **Healthchecks missed heartbeat:** check cloud VM/network status, SSH access,
  the collector, Prometheus and Grafana. Inspect the heartbeat contact point's
  last delivery attempt. An outbound/provider failure can also cause this alert.

For planned work, silence only the affected health alerts with an expiry. If
stopping the monitoring stack or VM, pause the Healthchecks check deliberately
and resume it afterward. A broad silence that includes the watchdog will cause
an external missed-heartbeat alert.

## Whole-host outages

Healthchecks detects missing heartbeats without relying on the VM to deliver an
alert. The website probe itself still runs on the VM: successful heartbeats do
not prove inbound HTTPS is reachable from another network. An independently
hosted HTTPS probe is an optional additional check for that failure mode. It
needs only the public website URL, never internal metrics or a controller token.

References: [Grafana alerting](https://grafana.com/docs/grafana/latest/alerting/set-up/configure-alertmanager/),
[file provisioning](https://grafana.com/docs/grafana/latest/alerting/set-up/provision-alerting-resources/file-provisioning/),
[ntfy Grafana template](https://docs.ntfy.sh/publish/#message-templating),
[Healthchecks](https://healthchecks.io/docs/),
[node_exporter textfiles](https://github.com/prometheus/node_exporter#textfile-collector),
[Prometheus retention](https://prometheus.io/docs/prometheus/latest/storage/).
