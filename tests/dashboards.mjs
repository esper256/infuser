import assert from 'node:assert/strict';
import {readdirSync, readFileSync, statSync} from 'node:fs';
import {join, relative} from 'node:path';
import test from 'node:test';
import {fileURLToPath} from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const dashboardRoot = join(root, 'deploy/monitoring/dashboards');
// Metrics produced by the scrape jobs in deploy/monitoring, not by Infuser text.
// Node collectors, blackbox HTTP probe, Prometheus, and Grafana/Prometheus process metrics.
const scraped = new Set(`
node_boot_time_seconds
node_cpu_seconds_total
node_filesystem_avail_bytes
node_filesystem_device_error
node_filesystem_readonly
node_filesystem_size_bytes
node_load1
node_load15
node_load5
node_memory_MemAvailable_bytes
node_memory_MemTotal_bytes
node_memory_SwapFree_bytes
node_memory_SwapTotal_bytes
node_procs_blocked
node_procs_running
probe_duration_seconds
probe_http_duration_seconds
probe_http_redirects
probe_http_ssl
probe_http_status_code
probe_ssl_earliest_cert_expiry
probe_success
process_resident_memory_bytes
prometheus_tsdb_head_chunks_storage_size_bytes
prometheus_tsdb_head_series
prometheus_tsdb_storage_blocks_bytes
prometheus_tsdb_wal_storage_size_bytes
scrape_duration_seconds
scrape_samples_scraped
go_goroutines
up
`.trim().split(/\s+/));
const functions = new Set(`
abs absent and avg avg_over_time bool bottomk by ceil changes clamp_max clamp_min
count count_over_time count_values delta deriv exp floor group_left group_right
histogram_quantile holt_winters idelta ignoring increase irate label_join label_replace
last_over_time ln log10 log2 max max_over_time min min_over_time offset on or
predict_linear present_over_time quantile rate resets round scalar sgn sort sort_desc
sqrt stddev stdvar sum sum_over_time time timestamp topk unless vector without
`.trim().split(/\s+/));

function walk(dir) {
  const files = [];
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) files.push(...walk(path));
    else if (name.endsWith('.json')) files.push(path);
  }
  return files;
}
function rustSources(dir) {
  const files = [];
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) files.push(...rustSources(path));
    else if (name.endsWith('.rs')) files.push(path);
  }
  return files;
}
function metricsIn(expr) {
  const stripped = expr
    .replace(/"(?:\\.|[^"\\])*"/g, ' ')
    .replace(/\$__[A-Za-z0-9_]+/g, ' ');
  const found = new Set();
  for (const match of stripped.matchAll(/[A-Za-z_:][A-Za-z0-9_:]*/g)) {
    const name = match[0];
    if (!functions.has(name) && (name === 'up' || name.includes('_'))) found.add(name);
  }
  return found;
}
function unitsOf(panel) {
  const units = [];
  const defaults = panel.fieldConfig?.defaults?.unit;
  if (defaults) units.push(defaults);
  for (const override of panel.fieldConfig?.overrides ?? []) {
    for (const property of override.properties ?? []) {
      if (property.id === 'unit' && property.value) units.push(property.value);
    }
  }
  return units;
}
const rateUnits = new Set(['ops', 'pps', 'Bps', 'binBps', 'cps', 'reqps']);

function panelsOf(dashboard) {
  const panels = [];
  for (const panel of dashboard.panels ?? []) {
    panels.push(panel);
    if (Array.isArray(panel.panels)) panels.push(...panel.panels);
  }
  return panels;
}
function exportedMetrics() {
  const text = rustSources(join(root, 'src')).map(path => readFileSync(path, 'utf8')).join('\n');
  const health = readFileSync(join(root, 'src/host_health.rs'), 'utf8');
  const histograms = new Set();
  const names = new Set();
  for (const match of text.matchAll(/# TYPE (infuser_[a-z0-9_]+) (histogram|counter|gauge)/g)) {
    names.add(match[1]);
    if (match[2] === 'histogram') histograms.add(match[1]);
  }
  // host_health names the other gauges in string literals and emits # TYPE from those names.
  for (const match of health.matchAll(/"(infuser_[a-z0-9_]+)"/g)) names.add(match[1]);
  return {names, histograms};
}

test('provisioned dashboards parse, stay unique, and name real metrics', () => {
  const files = walk(dashboardRoot);
  assert.ok(files.length >= 8, 'expected the Infuser and Host dashboard files');
  const {names, histograms} = exportedMetrics();
  assert.ok(names.has('infuser_check_success'));
  assert.ok(histograms.has('infuser_path_rtt_ms'));
  const uids = new Map();
  const referenced = new Set();
  for (const file of files) {
    const dashboard = JSON.parse(readFileSync(file, 'utf8'));
    assert.equal(typeof dashboard.uid, 'string');
    assert.ok(!uids.has(dashboard.uid), `duplicate uid ${dashboard.uid}`);
    uids.set(dashboard.uid, file);
    assert.equal(dashboard.schemaVersion, 39);
    const ids = new Set();
    const rects = [];
    for (const panel of panelsOf(dashboard)) {
      assert.equal(typeof panel.title, 'string');
      assert.ok((panel.description ?? '').trim().length >= 20, `${dashboard.uid} panel ${panel.id} needs a description`);
      assert.ok(!ids.has(panel.id), `${dashboard.uid} repeats panel id ${panel.id}`);
      ids.add(panel.id);
      const box = panel.gridPos;
      for (const other of rects) {
        const overlap = box.x < other.x + other.w && other.x < box.x + box.w
          && box.y < other.y + other.h && other.y < box.y + box.h;
        assert.equal(overlap, false, `${dashboard.uid} panels overlap`);
      }
      rects.push(box);
      assert.equal(panel.datasource?.uid, 'infuser-prometheus');
      const exprs = (panel.targets ?? []).map(query => query.expr ?? '');
      if (panel.type === 'heatmap' && exprs.some(expr => expr.includes('_ms_bucket'))) {
        assert.equal(
          panel.options?.yAxis?.unit,
          'ms',
          `${dashboard.uid} panel ${panel.id} heatmap buckets are milliseconds`,
        );
      }
      if (exprs.length > 0 && exprs.every(expr => expr.includes('histogram_quantile') && expr.includes('_ms'))) {
        assert.equal(
          panel.fieldConfig?.defaults?.unit,
          'ms',
          `${dashboard.uid} panel ${panel.id} quantile is in milliseconds`,
        );
      }
      if (unitsOf(panel).some(unit => rateUnits.has(unit))) {
        assert.match(
          panel.description,
          /per second/i,
          `${dashboard.uid} panel ${panel.id} should say the line is per second`,
        );
      }
      if (exprs.some(expr => /_total\b/.test(expr) && !/\b(rate|increase|histogram_quantile)\s*\(/.test(expr))) {
        assert.match(
          panel.description,
          /\btotal/i,
          `${dashboard.uid} panel ${panel.id} should say the counter is a total`,
        );
      }
      if (panel.fieldConfig?.defaults?.unit === 'dateTimeFromNow') {
        for (const expr of exprs) {
          assert.match(expr, /\*\s*1000\b/, `${dashboard.uid} panel ${panel.id} clock time should be milliseconds`);
        }
      }
      for (const query of panel.targets ?? []) {
        for (const name of metricsIn(query.expr)) referenced.add(name);
      }
    }
  }
  const missing = [];
  for (const name of names) {
    const used = referenced.has(name)
      || referenced.has(`${name}_bucket`)
      || referenced.has(`${name}_sum`)
      || referenced.has(`${name}_count`);
    if (!used) missing.push(name);
  }
  assert.deepEqual(missing, [], 'every exported Infuser metric should appear on a dashboard');
  const unknown = [];
  for (const name of referenced) {
    if (name.startsWith('infuser_')) {
      const base = name.replace(/_(bucket|sum|count)$/, '');
      if (!names.has(name) && !names.has(base)) unknown.push(name);
    } else if (!scraped.has(name)) unknown.push(name);
  }
  assert.deepEqual(unknown.sort(), []);
  const unusedScraped = [...scraped].filter(name => !referenced.has(name));
  assert.deepEqual(unusedScraped, []);

  const defaults = readFileSync(join(root, 'deploy/ansible/roles/infuser_host/defaults/main.yml'), 'utf8');
  const section = defaults.split('infuser_monitoring_files:')[1].split(/\ninfuser_/)[0];
  const owned = [...section.matchAll(/- (dashboards\/\S+)/g)].map(match => match[1]);
  const present = files.map(file => relative(dashboardRoot, file).split('\\').join('/')).map(file => `dashboards/${file}`);
  assert.deepEqual([...present].sort(), [...owned].sort());
});
