#!/usr/bin/env bash
# Reload Prometheus after a config change. Do not use docker kill: on Docker 29
# that marks the container as manually stopped, so unless-stopped skips it after
# a host reboot.
set -euo pipefail
container=${INFUSER_PROMETHEUS_CONTAINER:-infuser-monitoring-prometheus-1}
docker exec "$container" promtool check config /etc/prometheus/prometheus.yml
docker exec "$container" kill -HUP 1
