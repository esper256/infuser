use crate::{
    config::{NetworkPolicy, Settings},
    store::Instance,
};
use anyhow::{Context, Result, bail, ensure};
use async_trait::async_trait;
use serde_json::Value;
use std::{process::Stdio, time::Duration};
use tokio::process::Command;

pub(crate) const OWNER: &str = "org.infuser.controller";
pub(crate) const GAME: &str = "org.infuser.game";
const ATTEMPT: &str = "org.infuser.attempt";
mod diagnostics;
pub(crate) use diagnostics::retained_at;
pub use diagnostics::{capabilities as diagnostics_capabilities, retained as retained_diagnostics};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Health {
    Missing,
    Starting,
    Ready,
    Failed,
}

#[async_trait]
pub trait Engine: Send + Sync {
    async fn preflight(&self) -> Result<()>;
    async fn inventory(&self) -> Result<Vec<(String, String)>>;
    async fn ensure(&self, id: &str, instance: &Instance, owner: &str) -> Result<Health>;
    async fn health(&self, instance: &Instance, owner: &str, id: &str) -> Result<Health>;
    async fn remove(&self, id: &str, instance: &Instance, owner: &str) -> Result<()>;
    /// Remove only this game's named world volume. Test engines keep the default no-op.
    async fn discard_world(&self, _owner: &str, _id: &str) -> Result<()> {
        Ok(())
    }
    async fn diagnostics(
        &self,
        _id: &str,
        _instance: &Instance,
        _owner: &str,
    ) -> Result<Option<Value>> {
        Ok(None)
    }
    async fn web_address(
        &self,
        id: &str,
        instance: &Instance,
        owner: &str,
    ) -> Result<std::net::SocketAddr> {
        let _ = (id, owner);
        ensure!(instance.spec.web, "game is not an HTTP backend");
        ensure!(
            instance.spec.network == crate::config::NetworkPolicy::Internet,
            "engine cannot route internal game networks"
        );
        Ok((std::net::Ipv4Addr::LOCALHOST, instance.port).into())
    }
}

pub struct Docker {
    pub settings: Settings,
}

impl Docker {
    fn command(&self) -> Command {
        let mut command = Command::new("docker");
        // Terminal Ctrl+C must reach the sandbox first. Let any in-flight
        // create or commit finish before deleting objects by label.
        command.process_group(0);
        command
            .arg("--host")
            .arg(format!("unix://{}", self.settings.docker_socket.display()))
            .kill_on_drop(true);
        command
    }

    async fn run(&self, args: &[String], seconds: u64) -> Result<String> {
        let mut command = self.command();
        if args.windows(2).any(|pair| pair == ["--network", "none"]) {
            command.env("DOCKER_CONFIG", "/proc/self/infuser-empty");
        }
        let output = tokio::time::timeout(
            Duration::from_secs(seconds),
            command
                .args(args)
                .stdin(Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .context("Docker command timed out; its outcome may be uncertain")??;
        ensure!(
            output.status.success(),
            "Docker command failed: {}",
            String::from_utf8_lossy(&output.stderr)
                .chars()
                .take(500)
                .collect::<String>()
        );
        Ok(String::from_utf8(output.stdout)?)
    }

    async fn cmd(&self, args: &[&str]) -> Result<String> {
        self.run(&args.iter().map(|s| (*s).into()).collect::<Vec<_>>(), 15)
            .await
    }

    async fn object(&self, kind: &str, name: &str) -> Result<Option<Value>> {
        // List success with no exact match is absence. Other errors are never treated as absence.
        let filter = if kind == "container" {
            format!("name=^/{name}$")
        } else {
            format!("name=^{name}$")
        };
        let list = if kind == "container" {
            self.cmd(&[
                kind,
                "ls",
                "--all",
                "--filter",
                &filter,
                "--format",
                "{{.Names}}",
            ])
            .await?
        } else {
            self.cmd(&[kind, "ls", "--filter", &filter, "--format", "{{.Name}}"])
                .await?
        };
        if !list.lines().any(|line| line == name) {
            return Ok(None);
        }
        let value: Vec<Value> = serde_json::from_str(&self.cmd(&[kind, "inspect", name]).await?)?;
        Ok(Some(
            value.into_iter().next().context("empty Docker inspect")?,
        ))
    }

    fn owned(
        value: &Value,
        kind: &str,
        owner: &str,
        id: &str,
        attempt: Option<&str>,
    ) -> Result<()> {
        let labels = if kind == "container" {
            &value["Config"]["Labels"]
        } else {
            &value["Labels"]
        };
        ensure!(
            labels[OWNER] == owner
                && labels[GAME] == id
                && attempt.is_none_or(|a| labels[ATTEMPT] == a),
            "{kind} ownership mismatch; refusing to modify it"
        );
        Ok(())
    }

    async fn info(&self) -> Result<Value> {
        Ok(serde_json::from_str(
            &self.cmd(&["info", "--format", "{{json .}}"]).await?,
        )?)
    }

    async fn prepare(&self, id: &str, instance: &Instance, owner: &str) -> Result<()> {
        let info = self.info().await?;
        let root = info["DockerRootDir"]
            .as_str()
            .context("Docker root directory missing")?;
        let disk =
            rustix::fs::statvfs(root).context("cannot measure free space on Docker filesystem")?;
        ensure!(
            disk.f_bavail as u128 * disk.f_frsize as u128
                >= self.settings.disk_reserve_mb as u128 * 1024 * 1024,
            "Docker filesystem is below the free-space reserve"
        );
        let images: Vec<Value> = serde_json::from_str(
            &self
                .cmd(&["image", "inspect", &instance.spec.image])
                .await?,
        )?;
        let image = images
            .first()
            .context("missing game image; stage it before launching")?;
        let isolated = instance.spec.network == NetworkPolicy::Isolated;
        let labels = &image["Config"]["Labels"];
        if isolated {
            ensure!(
                crate::server_package::local_image_id(&instance.spec.image)
                    && image["Id"] == instance.spec.image
                    && labels[crate::server_package::EXECUTABLE_LABEL] == "1"
                    && labels["org.infuser.base.session-pipes"] == "1"
                    && image["Config"]["Entrypoint"] == serde_json::json!(["/infuser-guard"])
                    && image["Config"]["Healthcheck"]["Test"]
                        == serde_json::json!(["CMD", "/infuser-guard", "probe"])
                    && instance.spec.web
                    && !instance.spec.persistent
                    && instance.spec.container_port == 8080
                    && instance.spec.user == "1000:1000",
                "invalid isolated game image"
            );
        } else {
            ensure!(
                labels[crate::server_package::EXECUTABLE_LABEL].is_null(),
                "managed executable images require an isolated runtime"
            );
        }
        let architecture = match info["Architecture"].as_str().unwrap_or("") {
            "aarch64" => "arm64",
            "x86_64" => "amd64",
            other => other,
        };
        ensure!(
            image["Os"] == "linux" && image["Architecture"] == architecture,
            "game image must match the Docker host architecture ({architecture})"
        );
        let test = image["Config"]["Healthcheck"]["Test"][0]
            .as_str()
            .unwrap_or("");
        ensure!(
            test == "CMD" || test == "CMD-SHELL",
            "game image must define a readiness HEALTHCHECK"
        );
        ensure!(
            image["Config"]["Volumes"]
                .as_object()
                .is_none_or(|v| v.is_empty()),
            "image VOLUME declarations are unsupported; use persistent=true"
        );
        if isolated {
            return Ok(());
        }
        if let Some(network) = self.object("network", &instance.name).await? {
            Self::owned(&network, "network", owner, id, Some(&instance.attempt))?;
            ensure!(
                network["Internal"]
                    == (instance.spec.network == crate::config::NetworkPolicy::Internal),
                "game network policy mismatch"
            );
        } else {
            let owner_label = format!("{OWNER}={owner}");
            let game_label = format!("{GAME}={id}");
            let attempt_label = format!("{ATTEMPT}={}", instance.attempt);
            let mut args = vec![
                "network",
                "create",
                "--driver",
                "bridge",
                "--opt",
                "com.docker.network.bridge.enable_icc=false",
                "--label",
                &owner_label,
                "--label",
                &game_label,
                "--label",
                &attempt_label,
                &instance.name,
            ];
            if instance.spec.network == crate::config::NetworkPolicy::Internal {
                args.insert(2, "--internal");
            }
            self.cmd(&args).await?;
        }
        if instance.spec.persistent {
            let name = format!("infuser-{owner}-{id}-data");
            if let Some(volume) = self.object("volume", &name).await? {
                Self::owned(&volume, "volume", owner, id, None)?;
            } else {
                self.cmd(&[
                    "volume",
                    "create",
                    "--label",
                    &format!("{OWNER}={owner}"),
                    "--label",
                    &format!("{GAME}={id}"),
                    &name,
                ])
                .await?;
            }
        }
        Ok(())
    }

    pub fn create_args(&self, id: &str, i: &Instance, owner: &str) -> Vec<String> {
        let g = &i.spec;
        let isolated = g.network == NetworkPolicy::Isolated;
        let mut args: Vec<String> = [
            "container",
            "create",
            "--name",
            &i.name,
            "--network",
            if isolated { "none" } else { &i.name },
            "--read-only",
            "--init",
            "--cap-drop",
            "ALL",
            "--security-opt",
            "no-new-privileges:true",
            "--pids-limit",
            "128",
            "--restart",
            "no",
            "--user",
            &g.user,
            "--memory",
            &format!("{}m", g.memory_mb),
            "--memory-swap",
            &format!("{}m", g.memory_mb),
            "--cpus",
            &format!("{}.{:03}", g.cpu_millis / 1000, g.cpu_millis % 1000),
            "--tmpfs",
            "/tmp:rw,nosuid,nodev,noexec,size=32m,mode=1777",
            "--log-driver",
            "local",
            "--log-opt",
            "max-size=5m",
            "--log-opt",
            "max-file=2",
            "--label",
            "org.infuser.managed=true",
            "--label",
            &format!("{OWNER}={owner}"),
            "--label",
            &format!("{GAME}={id}"),
            "--label",
            &format!("{ATTEMPT}={}", i.attempt),
            "--env",
            &format!(
                "INFUSER_GAME_ID={}",
                std::fs::read_to_string(self.settings.state_dir.join("server-sources").join(id))
                    .unwrap_or_else(|_| id.into())
            ),
            "--env",
            &format!("INFUSER_DEPLOYMENT_ID={id}"),
            "--env",
            &format!("INFUSER_PORT={}", g.container_port),
            "--env",
            &format!("PORT={}", g.container_port),
            "--env",
            "INFUSER_DATA_DIR=/data",
        ]
        .iter()
        .map(|s| (*s).into())
        .collect();
        let bind = if g.web {
            "127.0.0.1".into()
        } else {
            self.settings.publish_ip.to_string()
        };
        if g.network == NetworkPolicy::Internet {
            for protocol in &g.protocols {
                args.extend([
                    "--publish".into(),
                    format!("{bind}:{}:{}/{protocol}", i.port, g.container_port),
                ]);
            }
        }
        if g.persistent {
            args.extend([
                "--mount".into(),
                format!("type=volume,source=infuser-{owner}-{id}-data,target=/data"),
            ]);
        }
        if !isolated
            && let Ok(token) =
                std::fs::read_to_string(self.settings.state_dir.join("server-keys").join(id))
        {
            args.extend([
                "--env".into(),
                format!("INFUSER_SERVER_TOKEN={}", token.trim()),
                "--env".into(),
                format!("INFUSER_API_URL=https://{}", self.settings.domain),
            ]);
        }
        if g.web
            && let Ok(key) = std::fs::read_to_string(
                self.settings
                    .state_dir
                    .join(crate::connections::PUBLIC_KEY_FILE),
            )
        {
            args.extend([
                "--env".into(),
                format!("INFUSER_CONNECTION_PUBLIC_KEY={}", key.trim()),
                "--env".into(),
                format!("INFUSER_INSTANCE_ID={}", i.attempt),
                "--env".into(),
                format!("INFUSER_CONNECTION_ISSUER=https://{}", self.settings.domain),
            ]);
            if let Ok(token) =
                crate::connections::instance_token(&self.settings.state_dir, owner, id, &i.attempt)
            {
                args.extend([
                    "--env".into(),
                    format!("INFUSER_INSTANCE_TOKEN={token}"),
                    "--env".into(),
                    if isolated {
                        "INFUSER_API_URL=http://127.0.0.1:7777".into()
                    } else {
                        format!("INFUSER_API_URL=https://{}", self.settings.domain)
                    },
                ]);
            }
        }
        args.push(g.image.clone());
        args
    }

    fn check_container(v: &Value, i: &Instance, owner: &str, id: &str) -> Result<()> {
        Self::owned(v, "container", owner, id, Some(&i.attempt))?;
        if i.spec.network == NetworkPolicy::Isolated {
            ensure!(
                v["Image"] == i.spec.image
                    && v["HostConfig"]["NetworkMode"] == "none"
                    && v["Config"]["Labels"][crate::server_package::EXECUTABLE_LABEL] == "1"
                    && v["Config"]["Labels"]["org.infuser.base.session-pipes"] == "1",
                "isolated instance mismatch"
            );
        }
        Ok(())
    }

    pub(crate) async fn pipe(
        &self,
        id: &str,
        i: &Instance,
        owner: &str,
        mode: &str,
    ) -> Result<tokio::process::Child> {
        ensure!(
            i.spec.network == NetworkPolicy::Isolated && matches!(mode, "api" | "gameplay"),
            "invalid session pipe"
        );
        let v = self
            .object("container", &i.name)
            .await?
            .context("missing server")?;
        Self::check_container(&v, i, owner, id)?;
        ensure!(v["State"]["Running"] == true, "server stopped");
        let container = v["Id"].as_str().context("missing container ID")?;
        Ok(self
            .command()
            .env("DOCKER_CONFIG", "/proc/self/infuser-empty")
            .args(["exec", "-i", container, "/infuser-guard", mode])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?)
    }

    fn status(value: Option<Value>) -> Health {
        let Some(v) = value else {
            return Health::Missing;
        };
        if !v["State"]["Running"].as_bool().unwrap_or(false) {
            return Health::Failed;
        }
        match v["State"]["Health"]["Status"].as_str() {
            Some("healthy") => Health::Ready,
            Some("starting") => Health::Starting,
            _ => Health::Failed,
        }
    }
}

#[async_trait]
impl Engine for Docker {
    async fn diagnostics(
        &self,
        id: &str,
        instance: &Instance,
        owner: &str,
    ) -> Result<Option<Value>> {
        self.capture_diagnostics(id, instance, owner).await
    }
    async fn web_address(
        &self,
        id: &str,
        instance: &Instance,
        owner: &str,
    ) -> Result<std::net::SocketAddr> {
        ensure!(
            instance.spec.network != crate::config::NetworkPolicy::Isolated,
            "isolated server requires an executable-capable host"
        );
        ensure!(instance.spec.web, "game is not an HTTP backend");
        if instance.spec.network != crate::config::NetworkPolicy::Internal {
            return Ok((std::net::Ipv4Addr::LOCALHOST, instance.port).into());
        }
        // Internal bridges have no published host port. Caddy runs in the host
        // network and can reach the owned container directly on its bridge.
        let object = self
            .object("container", &instance.name)
            .await?
            .context("game container disappeared")?;
        Self::owned(&object, "container", owner, id, Some(&instance.attempt))?;
        ensure!(
            Self::status(Some(object.clone())) == Health::Ready,
            "game container is not ready"
        );
        let address: std::net::Ipv4Addr =
            object["NetworkSettings"]["Networks"][&instance.name]["IPAddress"]
                .as_str()
                .context("game bridge address missing")?
                .parse()?;
        ensure!(
            !address.is_unspecified() && !address.is_loopback() && !address.is_multicast(),
            "invalid game bridge address"
        );
        Ok((address, instance.spec.container_port).into())
    }

    async fn preflight(&self) -> Result<()> {
        let v = self.info().await?;
        ensure!(v["OSType"] == "linux", "Linux Docker is required");
        for key in ["MemoryLimit", "SwapLimit", "CpuCfsQuota", "PidsLimit"] {
            ensure!(v[key] == true, "Docker cannot enforce {key}");
        }
        ensure!(
            v["MemTotal"].as_u64().unwrap_or(0) / 1024 / 1024
                >= self.settings.memory_budget_mb + 1024,
            "leave at least 1 GiB of host RAM outside the game budget"
        );
        ensure!(
            v["NCPU"].as_u64().unwrap_or(0) * 1000 >= self.settings.cpu_budget_millis,
            "CPU budget exceeds host capacity"
        );
        Ok(())
    }

    async fn inventory(&self) -> Result<Vec<(String, String)>> {
        let output = self
            .cmd(&[
                "container",
                "ls",
                "--all",
                "--filter",
                "label=org.infuser.managed=true",
                "--format",
                "{{.Names}} {{.Label \"org.infuser.controller\"}}",
            ])
            .await?;
        output
            .lines()
            .map(|s| {
                s.split_once(' ')
                    .map(|(n, o)| (n.into(), o.into()))
                    .context("invalid Docker inventory")
            })
            .collect()
    }

    async fn ensure(&self, id: &str, i: &Instance, owner: &str) -> Result<Health> {
        let mut object = self.object("container", &i.name).await?;
        if let Some(v) = &object {
            Self::check_container(v, i, owner, id)?;
        } else {
            self.prepare(id, i, owner).await?;
            let mut args = self.create_args(id, i, owner);
            if i.spec.network == crate::config::NetworkPolicy::Internal {
                let network = self
                    .object("network", &i.name)
                    .await?
                    .context("game network disappeared")?;
                let gateway: std::net::Ipv4Addr = network["IPAM"]["Config"][0]["Gateway"]
                    .as_str()
                    .context("internal game gateway missing")?
                    .parse()?;
                let at = args.len() - 1;
                args.splice(
                    at..at,
                    [
                        "--add-host".into(),
                        format!("{}:{gateway}", self.settings.domain),
                        "--dns".into(),
                        "127.0.0.1".into(),
                    ],
                );
            }
            if i.spec.network == NetworkPolicy::Isolated {
                ensure!(
                    args.iter()
                        .any(|a| a.starts_with("INFUSER_INSTANCE_TOKEN=")),
                    "missing scoped credentials"
                );
            }
            self.run(&args, 20).await?;
            object = self.object("container", &i.name).await?;
        }
        if object
            .as_ref()
            .is_some_and(|v| v["State"]["Status"] == "created")
        {
            self.cmd(&["container", "start", &i.name]).await?;
        }
        self.health(i, owner, id).await
    }

    async fn health(&self, i: &Instance, owner: &str, id: &str) -> Result<Health> {
        let v = self.object("container", &i.name).await?;
        if let Some(v) = &v {
            Self::check_container(v, i, owner, id)?;
        }
        Ok(Self::status(v))
    }

    async fn remove(&self, id: &str, i: &Instance, owner: &str) -> Result<()> {
        if let Some(v) = self.object("container", &i.name).await? {
            Self::owned(&v, "container", owner, id, Some(&i.attempt))?;
            if v["State"]["Running"] == true {
                self.run(
                    &[
                        "container".into(),
                        "stop".into(),
                        "--time".into(),
                        i.spec.stop_seconds.to_string(),
                        i.name.clone(),
                    ],
                    i.spec.stop_seconds + 15,
                )
                .await?;
            }
            // Keep a bounded report after stop (including shutdown output) and
            // before removal. A logging failure must not prevent cleanup.
            match self.capture_diagnostics(id, i, owner).await {
                Ok(Some(report)) => {
                    if let Err(error) = diagnostics::retain(&self.settings, id, report) {
                        tracing::warn!(app_id = id, attempt = %i.attempt, %error, "Could not retain game diagnostics");
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(app_id = id, attempt = %i.attempt, %error, "Could not capture game diagnostics")
                }
            }
            self.cmd(&["container", "rm", "--volumes", &i.name]).await?;
        }
        if let Some(v) = self.object("network", &i.name).await? {
            Self::owned(&v, "network", owner, id, Some(&i.attempt))?;
            self.cmd(&["network", "rm", &i.name]).await?;
        }
        if self.object("container", &i.name).await?.is_some() {
            bail!("container still present after removal");
        }
        Ok(())
    }

    async fn discard_world(&self, owner: &str, id: &str) -> Result<()> {
        let name = format!("infuser-{owner}-{id}-data");
        ensure!(
            name.len() <= 128
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "invalid game volume name"
        );
        let listed = self
            .cmd(&[
                "volume",
                "ls",
                "--quiet",
                "--filter",
                &format!("name=^{name}$"),
            ])
            .await?;
        if listed.lines().any(|line| line == name) {
            self.cmd(&["volume", "rm", "--force", &name]).await?;
        }
        Ok(())
    }
}
