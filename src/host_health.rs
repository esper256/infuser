//! Independent host checks; the daemon cannot diagnose its own total outage.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub controller_config: PathBuf,
    #[serde(default)]
    pub services: Vec<String>,
    #[serde(default)]
    pub containers: Vec<String>,
    pub backup_work_dir: Option<PathBuf>,
    pub updater_state_dir: Option<PathBuf>,
    /// Separate, sanitized textfile directory readable by node_exporter.
    pub metrics_dir: Option<PathBuf>,
    #[serde(default)]
    pub recover_unresponsive_daemon: bool,
}
impl Settings {
    pub fn load(path: &Path) -> Result<Self> {
        let value: Self = toml::from_str(&fs::read_to_string(path)?)?;
        ensure!(
            value.controller_config.is_absolute(),
            "controller config path must be absolute"
        );
        for path in [
            &value.backup_work_dir,
            &value.updater_state_dir,
            &value.metrics_dir,
        ]
        .into_iter()
        .flatten()
        {
            ensure!(path.is_absolute(), "operations paths must be absolute");
        }
        ensure!(
            value.services.len() <= 16 && value.containers.len() <= 16,
            "too many host checks"
        );
        for name in value.services.iter().chain(&value.containers) {
            ensure!(
                !name.is_empty()
                    && name.len() <= 128
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.@-".contains(&b)),
                "invalid service/container name"
            );
        }
        Ok(value)
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Check {
    pub id: String,
    pub ok: bool,
    pub detail: String,
    pub action: String,
}
#[derive(Default, Serialize, Deserialize)]
pub struct Report {
    pub version: u32,
    pub at: u64,
    pub build: String,
    pub free_bytes: u64,
    pub checks: Vec<Check>,
    pub storage: BTreeMap<String, u64>,
    pub storage_at: u64,
    pub failures: BTreeMap<String, u32>,
    pub last_restart: u64,
    #[serde(default)]
    pub restarts: BTreeMap<String, u64>,
    #[serde(default)]
    pub backup_verified_at: u64,
    #[serde(default)]
    pub backup_configured: bool,
    #[serde(default)]
    pub maintenance: bool,
    /// Current updater phase name, or empty when no deployment report exists.
    #[serde(default)]
    pub update_phase: String,
    #[serde(default)]
    pub update_checked_at: u64,
    #[serde(default)]
    pub update_activations: u64,
    #[serde(default)]
    pub update_rollbacks: u64,
    #[serde(default)]
    pub deploy_activated_at: u64,
    #[serde(default)]
    pub deploy_rolled_back_at: u64,
    #[serde(default)]
    pub deploy_kept_at: u64,
}
impl Report {
    pub fn observe(&mut self, checks: Vec<Check>, time: u64) {
        for check in &checks {
            let count = self.failures.entry(check.id.clone()).or_default();
            *count = if check.ok { 0 } else { count.saturating_add(1) };
        }
        self.failures
            .retain(|id, _| checks.iter().any(|c| &c.id == id));
        self.checks = checks;
        self.at = time;
        self.version = 1;
    }
    /// Low-cardinality host metrics; no accounts, game names, URLs or credentials.
    /// Grafana owns alert state, deduplication and notification delivery.
    pub fn prometheus(&self) -> String {
        let mut text = String::new();
        for (name, value) in [
            ("infuser_collector_timestamp_seconds", self.at),
            ("infuser_disk_available_bytes", self.free_bytes),
            ("infuser_storage_timestamp_seconds", self.storage_at),
            (
                "infuser_backup_verified_timestamp_seconds",
                self.backup_verified_at,
            ),
            ("infuser_maintenance", u64::from(self.maintenance)),
            (
                "infuser_backup_configured",
                u64::from(self.backup_configured),
            ),
            ("infuser_recovery_timestamp_seconds", self.last_restart),
        ] {
            text.push_str(&format!("# TYPE {name} gauge\n{name} {value}\n"));
        }
        text.push_str("# TYPE infuser_check_success gauge\n");
        for check in &self.checks {
            text.push_str(&format!(
                "infuser_check_success{{check=\"{}\"}} {}\n",
                label(&check.id),
                u8::from(check.ok)
            ));
        }
        text.push_str("# TYPE infuser_storage_bytes gauge\n");
        for (category, bytes) in &self.storage {
            text.push_str(&format!(
                "infuser_storage_bytes{{category=\"{}\"}} {bytes}\n",
                label(category)
            ));
        }
        text.push_str("# TYPE infuser_service_restarts gauge\n");
        for (service, count) in &self.restarts {
            text.push_str(&format!(
                "infuser_service_restarts{{service=\"{}\"}} {count}\n",
                label(service)
            ));
        }
        text.push_str("# TYPE infuser_update_phase gauge\n");
        for phase in [
            "checking",
            "downloading",
            "waiting",
            "activating",
            "current",
            "failed",
        ] {
            text.push_str(&format!(
                "infuser_update_phase{{phase=\"{phase}\"}} {}\n",
                u8::from(self.update_phase == phase)
            ));
        }
        text.push_str("# TYPE infuser_update_checked_timestamp_seconds gauge\n");
        if self.update_checked_at > 0 {
            text.push_str(&format!(
                "infuser_update_checked_timestamp_seconds {}\n",
                self.update_checked_at
            ));
        }
        text.push_str("# TYPE infuser_update_activations_total counter\n");
        text.push_str(&format!(
            "infuser_update_activations_total {}\n",
            self.update_activations
        ));
        text.push_str("# TYPE infuser_update_rollbacks_total counter\n");
        text.push_str(&format!(
            "infuser_update_rollbacks_total {}\n",
            self.update_rollbacks
        ));
        text.push_str("# TYPE infuser_deploy_outcome_timestamp_seconds gauge\n");
        for (result, at) in [
            ("activated", self.deploy_activated_at),
            ("rolled_back", self.deploy_rolled_back_at),
            ("kept", self.deploy_kept_at),
        ] {
            if at > 0 {
                text.push_str(&format!(
                    "infuser_deploy_outcome_timestamp_seconds{{result=\"{result}\"}} {at}\n"
                ));
            }
        }
        text
    }
}
fn label(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('"', "\\\"")
}
async fn command(program: &str, args: &[&str]) -> Result<String> {
    let result = tokio::time::timeout(
        Duration::from_secs(8),
        tokio::process::Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await??;
    ensure!(result.status.success(), "host check failed");
    Ok(String::from_utf8(result.stdout)?)
}
fn check(id: &str, ok: bool, detail: impl Into<String>, action: &str) -> Check {
    Check {
        id: id.into(),
        ok,
        detail: detail.into(),
        action: action.into(),
    }
}
pub fn tree_bytes(path: &Path) -> Result<u64> {
    let metadata = path.symlink_metadata()?;
    if !metadata.is_dir() {
        return Ok(metadata.len());
    }
    let mut bytes = 0u64;
    for entry in fs::read_dir(path)? {
        bytes = bytes.saturating_add(tree_bytes(&entry?.path())?);
    }
    Ok(bytes)
}
pub async fn collect(settings: &Settings) -> Result<Report> {
    let config = crate::config::Config::load(&settings.controller_config)?;
    let root = &config.controller.state_dir;
    let report_file = root.join("host-health.json");
    let mut report: Report = fs::read(&report_file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let time = crate::controller::now();
    let mut checks = Vec::new();
    let disk = rustix::fs::statvfs(root)?;
    report.free_bytes = disk.f_bavail.saturating_mul(disk.f_frsize);
    checks.push(check("disk",report.free_bytes>=config.controller.disk_reserve_mb*1024*1024,
        format!("{} MiB free",report.free_bytes/1024/1024),"Review storage usage; reclaim disposable files or add capacity. Saves and worlds are never automatically deleted."));
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let token = fs::read_to_string(&config.controller.token_file)?;
    let api = http
        .get(format!(
            "http://127.0.0.1:{}/v1/operations",
            config.controller.api_port
        ))
        .bearer_auth(token.trim())
        .send()
        .await;
    let api = match api {
        Ok(r) if r.status().is_success() => r.json::<Value>().await.ok(),
        _ => None,
    };
    let api_ok = api.as_ref().is_some_and(|v| {
        v["database_ok"] == true
            && v["lifecycle_age_seconds"]
                .as_u64()
                .is_some_and(|age| age < 30)
    });
    if let Some(value) = &api {
        report.build = value["build"].as_str().unwrap_or("unknown").into();
    }
    let paused = settings
        .backup_work_dir
        .as_ref()
        .is_some_and(|p| p.join("service-paused").exists());
    report.maintenance = paused;
    checks.push(check(
        "controller",
        api_ok || paused,
        if paused {
            "Backup staging in progress"
        } else if api_ok {
            "API, database and lifecycle are responsive"
        } else {
            "Controller readiness check failed"
        },
        "Inspect infuser.service and its recent journal.",
    ));
    let docker_host = format!("unix://{}", config.controller.docker_socket.display());
    let docker_ok = command(
        "docker",
        &[
            "--host",
            &docker_host,
            "info",
            "--format",
            "{{.ServerVersion}}",
        ],
    )
    .await
    .is_ok();
    checks.push(check(
        "docker",
        docker_ok,
        "Docker Engine availability",
        "Inspect docker.service; controller recovery waits for owned resources.",
    ));
    let auth_ok = http
        .get(&config.controller.auth_url)
        .send()
        .await
        .is_ok_and(|r| matches!(r.status().as_u16(), 200 | 202 | 401 | 403));
    checks.push(check(
        "login",
        auth_ok,
        "Local login service availability",
        "Inspect the login container and its configuration.",
    ));
    // Public HTTPS and certificate checks belong to blackbox_exporter. Keep
    // recovery independent of external DNS/network failures.
    for service in &settings.services {
        let output = command(
            "systemctl",
            &[
                "show",
                service,
                "--property=ActiveState",
                "--property=MemoryMax",
                "--property=TasksMax",
                "--property=NRestarts",
            ],
        )
        .await;
        let ok = (paused && service == "infuser.service")
            || output
                .as_ref()
                .is_ok_and(|s| s.lines().any(|l| l == "ActiveState=active"));
        checks.push(check(
            &format!("service:{service}"),
            ok,
            format!("{service} {}", if ok { "active" } else { "unavailable" }),
            "Inspect the service journal and installed unit.",
        ));
        if service == "infuser.service"
            && let Ok(output) = output
        {
            let properties: BTreeMap<_, _> =
                output.lines().filter_map(|l| l.split_once('=')).collect();
            let adequate = properties
                .get("MemoryMax")
                .and_then(|v| v.parse::<u64>().ok())
                .is_some_and(|v| v >= 512 * 1024 * 1024)
                && properties
                    .get("TasksMax")
                    .and_then(|v| v.parse::<u64>().ok())
                    .is_some_and(|v| v >= 128);
            checks.push(check("service-limits",adequate,"Installed daemon limits match the supported minimum","Install the current service template and reload systemd; binary updates do not install units."));
            let restarts = properties
                .get("NRestarts")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            let previous = report
                .restarts
                .insert(service.clone(), restarts)
                .unwrap_or(restarts);
            checks.push(check(
                "restart-loop",
                restarts.saturating_sub(previous) == 0 || restarts < 3,
                "Automatic daemon restart activity",
                "Inspect repeated failures before retrying or changing resource limits.",
            ));
        }
    }
    for container in &settings.containers {
        let output = command(
            "docker",
            &[
                "--host",
                &docker_host,
                "inspect",
                "--format",
                "{{.State.Running}} {{if .State.Health}}{{.State.Health.Status}}{{end}}",
                container,
            ],
        )
        .await;
        let ok = output
            .as_ref()
            .is_ok_and(|s| matches!(s.trim(), "true" | "true healthy"));
        checks.push(check(
            &format!("container:{container}"),
            ok,
            format!(
                "{container} {}",
                if ok {
                    "running"
                } else {
                    "unavailable or unhealthy"
                }
            ),
            "Inspect this shared service's logs and restart policy.",
        ));
    }
    report.backup_configured = settings.backup_work_dir.is_some();
    if let Some(work) = &settings.backup_work_dir {
        let healthy: Option<Value> = fs::read(work.join("last-healthy.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        report.backup_verified_at = healthy
            .as_ref()
            .and_then(|v| v["verified_at"].as_u64())
            .unwrap_or(0);
        let age = healthy
            .as_ref()
            .and_then(|v| v["verified_at"].as_u64())
            .map(|t| time.saturating_sub(t));
        checks.push(check("backup",age.is_some_and(|age|age<36*3600),age.map_or("No verified backup recorded".into(),|s|format!("Last verified backup {} hours ago",s/3600)),"Inspect infuser-backup.service, destination access and free space. A busy server defers backups."));
        checks.push(check("backup-attempt",!work.join("last-failure.json").exists(),"Latest backup attempt","Inspect infuser-backup.service; the previous healthy remote snapshot is retained after failure."));
    }
    if let Some(work) = &settings.updater_state_dir {
        checks.push(check("update",!work.join("failed-release").exists(),"Automatic deployment rollback status","Inspect infuser-update.service; a failed release remains held until a newer build or explicit retry."));
        let holding = api
            .as_ref()
            .and_then(|value| value["update_holding"].as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        checks.push(update_wait(work, root, &holding));
        let rollback = work.join("rollback");
        if rollback.join("last-failure.json").exists() || rollback.join("latest.json").exists() {
            let ok = crate::rollback::record_ok(&rollback);
            checks.push(check(
                "rollback-snapshot",
                ok,
                if ok {
                    "Pre-update database snapshot is present"
                } else {
                    "Pre-update database snapshot failed or is incomplete"
                },
                "Free disk space if the filesystem is tight, then inspect infuser-update.service. The running release was left in place.",
            ));
        }
    }
    if time.saturating_sub(report.storage_at) > 3600 {
        for category in [
            "content",
            "server-sources",
            "publish-captures",
            "runtime-diagnostics",
            "upload-staging",
        ] {
            let path = root.join(category);
            report.storage.insert(
                category.into(),
                if path.exists() { tree_bytes(&path)? } else { 0 },
            );
        }
        for category in ["platform.sqlite", "platform.sqlite-wal"] {
            report.storage.insert(
                category.into(),
                fs::metadata(root.join(category))
                    .map(|m| m.len())
                    .unwrap_or(0),
            );
        }
        report.storage_at = time;
    }
    report.observe(checks, time);
    note_updates(&mut report, root);
    if settings.recover_unresponsive_daemon
        && !paused
        && docker_ok
        && report.failures.get("controller").copied().unwrap_or(0) >= 3
        && time.saturating_sub(report.last_restart) >= 300
        && command("systemctl", &["is-active", "infuser.service"])
            .await
            .is_ok()
    {
        report.last_restart = time;
        // Persist the cooldown before acting, including if the recovery command fails.
        write_report(&report_file, &report)?;
        let _ = command("systemctl", &["--no-block", "restart", "infuser.service"]).await;
        tracing::warn!("Restart requested after three failed controller readiness checks");
    }
    write_report(&report_file, &report)?;
    if let Some(directory) = &settings.metrics_dir {
        fs::create_dir_all(directory)?;
        let path = directory.join("infuser.prom");
        let mut text = report.prometheus();
        merge_state_metrics(&mut text, root, time);
        crate::private_file::replace(&path, text.as_bytes())?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o644))?;
    }
    Ok(report)
}
fn update_wait(updater_dir: &Path, state_dir: &Path, holding: &[String]) -> Check {
    let deferred_path = updater_dir.join("deferred-release");
    let deferred = fs::read_to_string(&deferred_path)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let fresh = deferred.is_none()
        || fs::metadata(&deferred_path)
            .and_then(|meta| meta.modified())
            .ok()
            .is_some_and(|modified| {
                modified.elapsed().unwrap_or_default() < Duration::from_secs(24 * 3600)
            });
    let record = fs::read(state_dir.join("deployment.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<crate::deployment::Record>(&bytes).ok());
    let report = record.as_ref().and_then(|record| record.report.as_ref());
    let waiting = deferred.is_some()
        || report.is_some_and(|report| report.phase == crate::deployment::Phase::Waiting);
    if !waiting {
        return check(
            "update-wait",
            true,
            "No update waiting",
            "No action needed.",
        );
    }
    let because = if report.is_some_and(|report| report.maintenance_blocked) {
        "another job on this computer, such as a backup".to_owned()
    } else if let Some(wait) = record.as_ref().and_then(|record| record.host_wait.as_ref()) {
        match wait.step {
            crate::deployment::HostStep::Reboot => "a reboot".to_owned(),
            crate::deployment::HostStep::Ansible => "Ansible".to_owned(),
        }
    } else {
        let reasons = holding
            .iter()
            .map(|reason| clip_reason(reason))
            .filter(|reason| !reason.is_empty())
            .take(3)
            .collect::<Vec<_>>()
            .join(" ");
        if reasons.is_empty() {
            "the next updater check".to_owned()
        } else {
            reasons
        }
    };
    let overdue = if fresh {
        String::new()
    } else {
        " It has been waiting for more than 24 hours.".to_owned()
    };
    let sentence = if because.ends_with('.') {
        because
    } else {
        format!("{because}.")
    };
    check(
        "update-wait",
        fresh,
        format!("Update waiting to install: {sentence}{overdue}"),
        "Open Operator tools to see what it is waiting on. Authorizing one update skips that wait.",
    )
}
fn clip_reason(value: &str) -> String {
    let mut text = String::new();
    for character in value.chars() {
        if text.chars().count() >= 180 {
            break;
        }
        if !character.is_control() {
            text.push(character);
        }
    }
    text.trim().to_owned()
}
fn note_updates(report: &mut Report, root: &Path) {
    report.update_phase.clear();
    report.update_checked_at = 0;
    report.deploy_activated_at = 0;
    report.deploy_rolled_back_at = 0;
    report.deploy_kept_at = 0;
    if let Some(record) = fs::read(root.join("deployment.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<crate::deployment::Record>(&bytes).ok())
    {
        report.update_checked_at = record.checked_at;
        if let Some(inner) = record.report {
            report.update_phase = match inner.phase {
                crate::deployment::Phase::Checking => "checking",
                crate::deployment::Phase::Downloading => "downloading",
                crate::deployment::Phase::Waiting => "waiting",
                crate::deployment::Phase::Activating => "activating",
                crate::deployment::Phase::Current => "current",
                crate::deployment::Phase::Failed => "failed",
            }
            .into();
        }
    }
    let totals = crate::deploy_outcomes::totals(root);
    report.update_activations = totals.activations;
    report.update_rollbacks = totals.rollbacks;
    report.deploy_activated_at = totals.activated_at;
    report.deploy_rolled_back_at = totals.rolled_back_at;
    report.deploy_kept_at = totals.kept_at;
}
/// Copies relay textfiles, then `activity.prom` only when its timestamp gauge
/// is present and recent. A symlink is not opened. `infuser_activity_fresh` is
/// 1 when the activity file was copied and 0 when it was left out.
fn merge_state_metrics(text: &mut String, root: &Path, now: u64) {
    for name in ["turn-client.prom", "turn-relay.prom"] {
        if let Some(extra) = read_state_prom(&root.join(name)) {
            append_prom(text, &extra);
        }
    }
    let activity = read_state_prom(&root.join(crate::product_metrics::FILE_NAME))
        .filter(|extra| activity_is_fresh(extra, now));
    if let Some(extra) = &activity {
        append_prom(text, extra);
    }
    let fresh = u8::from(activity.is_some());
    text.push_str("# TYPE infuser_activity_fresh gauge\n");
    text.push_str(&format!("infuser_activity_fresh {fresh}\n"));
}

fn append_prom(text: &mut String, extra: &str) {
    text.push('\n');
    text.push_str(extra);
    if !extra.ends_with('\n') {
        text.push('\n');
    }
}

fn activity_is_fresh(text: &str, now: u64) -> bool {
    crate::product_metrics::timestamp_seconds(text)
        .is_some_and(|stamp| now.saturating_sub(stamp) <= crate::product_metrics::FRESH_FOR_SECONDS)
}

/// Reads a state-directory textfile without following a symlink.
fn read_state_prom(path: &Path) -> Option<String> {
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    let mut extra = String::new();
    file.read_to_string(&mut extra).ok()?;
    if extra.len() > 65_536 || extra.contains('\0') {
        None
    } else {
        Some(extra)
    }
}

fn write_report(path: &Path, report: &Report) -> Result<()> {
    crate::private_file::replace(path, &serde_json::to_vec(report)?)?;
    // Contains sanitized status only. State directory still restricts access.
    fs::set_permissions(path, fs::Permissions::from_mode(0o644))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deployment::{HostPolicy, HostStep, Phase, Report, Tracker};
    use std::time::SystemTime;

    fn layout() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        let updater = root.path().join("updater");
        fs::create_dir(&state).unwrap();
        fs::create_dir(&updater).unwrap();
        (root, state, updater)
    }
    fn report(phase: Phase, blocked: bool) -> Report {
        Report {
            release: Some("a".repeat(40)),
            built_at: None,
            phase,
            maintenance_blocked: blocked,
        }
    }

    #[test]
    fn update_gauges_name_the_phase_and_keep_activation_totals() {
        let mut report = super::Report {
            update_phase: "current".into(),
            update_checked_at: 1_700_000_000,
            update_activations: 4,
            update_rollbacks: 1,
            deploy_activated_at: 1_700_000_100,
            deploy_rolled_back_at: 1_699_000_000,
            ..super::Report::default()
        };
        let text = report.prometheus();
        assert!(text.contains("infuser_update_phase{phase=\"current\"} 1\n"));
        assert!(text.contains("infuser_update_phase{phase=\"failed\"} 0\n"));
        assert!(text.contains("infuser_update_checked_timestamp_seconds 1700000000\n"));
        assert!(text.contains("infuser_update_activations_total 4\n"));
        assert!(text.contains("infuser_update_rollbacks_total 1\n"));
        assert!(text.contains(
            "infuser_deploy_outcome_timestamp_seconds{result=\"activated\"} 1700000100\n"
        ));
        assert!(text.contains(
            "infuser_deploy_outcome_timestamp_seconds{result=\"rolled_back\"} 1699000000\n"
        ));
        assert!(!text.contains("result=\"kept\""));
        report.update_checked_at = 0;
        report.deploy_activated_at = 0;
        report.deploy_rolled_back_at = 0;
        let hidden = report.prometheus();
        assert!(!hidden.contains("infuser_update_checked_timestamp_seconds 0"));
        assert!(!hidden.contains("infuser_deploy_outcome_timestamp_seconds{"));
    }

    #[test]
    fn idle_update_wait_does_not_say_an_update_is_waiting() {
        let (_root, state, updater) = layout();
        let tracker = Tracker::open(&state).unwrap();
        tracker.report(report(Phase::Current, false)).unwrap();
        fs::write(updater.join("failed-release"), b"not-this-check").unwrap();
        let check = update_wait(&updater, &state, &[]);
        assert!(check.ok);
        assert_eq!(check.detail, "No update waiting");
        assert!(!check.detail.contains("waiting to install"));
    }

    #[test]
    fn waiting_update_names_the_reason_and_ages_out() {
        let (_root, state, updater) = layout();
        let tracker = Tracker::open(&state).unwrap();
        tracker.report(report(Phase::Waiting, false)).unwrap();
        fs::write(updater.join("deferred-release"), "b".repeat(40)).unwrap();
        let fresh = update_wait(
            &updater,
            &state,
            &["Receiving \"Pond\" from an agent, started 2 minutes ago.".into()],
        );
        assert!(fresh.ok);
        assert_eq!(
            fresh.detail,
            "Update waiting to install: Receiving \"Pond\" from an agent, started 2 minutes ago."
        );
        tracker.report(report(Phase::Waiting, true)).unwrap();
        let blocked = update_wait(&updater, &state, &["Receiving \"Pond\".".into()]);
        assert!(blocked.ok);
        assert_eq!(
            blocked.detail,
            "Update waiting to install: another job on this computer, such as a backup."
        );
        tracker.report(report(Phase::Waiting, false)).unwrap();
        tracker
            .note_host_wait(HostStep::Reboot, HostPolicy::Release)
            .unwrap();
        let reboot = update_wait(&updater, &state, &[]);
        assert_eq!(reboot.detail, "Update waiting to install: a reboot.");
        let file = fs::File::options()
            .write(true)
            .open(updater.join("deferred-release"))
            .unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(25 * 3600))
            .unwrap();
        let stale = update_wait(&updater, &state, &[]);
        assert!(!stale.ok);
        assert!(stale.detail.contains("a reboot."));
        assert!(
            stale
                .detail
                .contains("It has been waiting for more than 24 hours.")
        );
    }

    fn activity_body(stamp: u64) -> String {
        format!(
            "infuser_sessions_active{{kind=\"peer\"}} 2\ninfuser_activity_timestamp_seconds {stamp}\n"
        )
    }

    #[test]
    fn activity_prom_is_copied_only_when_its_timestamp_is_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let now = 1_700_000_000;
        let limit = crate::product_metrics::FRESH_FOR_SECONDS;
        fs::write(
            root.join("turn-client.prom"),
            "infuser_turn_allocations 1\n",
        )
        .unwrap();
        fs::write(root.join("activity.prom"), activity_body(now - limit)).unwrap();
        let mut fresh = String::new();
        merge_state_metrics(&mut fresh, root, now);
        assert!(fresh.contains("infuser_turn_allocations 1\n"));
        assert!(fresh.contains("infuser_sessions_active{kind=\"peer\"} 2\n"));
        assert!(fresh.contains("infuser_activity_timestamp_seconds"));
        assert!(fresh.contains("infuser_activity_fresh 1\n"));

        fs::write(root.join("activity.prom"), activity_body(now - limit - 1)).unwrap();
        let mut stale = String::new();
        merge_state_metrics(&mut stale, root, now);
        assert!(stale.contains("infuser_turn_allocations 1\n"));
        assert!(!stale.contains("infuser_sessions_active"));
        assert!(!stale.contains("infuser_activity_timestamp_seconds"));
        assert!(stale.contains("infuser_activity_fresh 0\n"));

        fs::write(
            root.join("activity.prom"),
            "infuser_sessions_active{kind=\"peer\"} 9\n",
        )
        .unwrap();
        let mut absent = String::new();
        merge_state_metrics(&mut absent, root, now);
        assert!(!absent.contains("infuser_sessions_active"));
        assert!(absent.contains("infuser_activity_fresh 0\n"));

        fs::write(
            root.join("activity.prom"),
            "infuser_activity_timestamp_seconds{kind=\"peer\"} 1700000000\ninfuser_sessions_active{kind=\"peer\"} 4\n",
        )
        .unwrap();
        let mut labeled = String::new();
        merge_state_metrics(&mut labeled, root, now);
        assert!(!labeled.contains("infuser_sessions_active"));
        assert!(labeled.contains("infuser_activity_fresh 0\n"));

        fs::remove_file(root.join("activity.prom")).unwrap();
        let mut missing = String::new();
        merge_state_metrics(&mut missing, root, now);
        assert!(missing.contains("infuser_turn_allocations 1\n"));
        assert!(!missing.contains("infuser_sessions_active"));
        assert!(missing.contains("infuser_activity_fresh 0\n"));
    }

    #[test]
    fn state_prom_symlinks_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let secret = root.join("secret.prom");
        fs::write(
            &secret,
            "infuser_sessions_active{kind=\"peer\"} 7\ninfuser_activity_timestamp_seconds 1\ninfuser_turn_allocations 4\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(&secret, root.join("activity.prom")).unwrap();
        std::os::unix::fs::symlink(&secret, root.join("turn-client.prom")).unwrap();
        std::os::unix::fs::symlink(&secret, root.join("turn-relay.prom")).unwrap();
        let mut text = String::new();
        merge_state_metrics(&mut text, root, 1);
        assert!(!text.contains("infuser_sessions_active"));
        assert!(!text.contains("infuser_turn_allocations"));
        assert!(text.contains("infuser_activity_fresh 0\n"));
        assert!(secret.exists());
    }
}
