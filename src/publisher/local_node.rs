//! Local development engine shared by the SDK sandbox and dedicated fixture.
use crate::{
    docker::{Engine, Health},
    store::Instance,
};
use anyhow::Result;
use async_trait::async_trait;
use std::{path::PathBuf, process::Stdio};
use tokio::{
    process::{Child, Command},
    sync::Mutex,
};

pub struct Runtime {
    pub node: String,
    /// None keeps an already running local legacy server under author control.
    pub entry: Option<PathBuf>,
    pub health_path: String,
    pub state: PathBuf,
    pub api: String,
    pub port: u16,
    pub child: Mutex<Option<(String, Child)>>,
}
#[async_trait]
impl Engine for Runtime {
    async fn preflight(&self) -> Result<()> {
        Ok(())
    }
    async fn inventory(&self) -> Result<Vec<(String, String)>> {
        Ok(vec![])
    }
    async fn ensure(&self, id: &str, instance: &Instance, owner: &str) -> Result<Health> {
        let mut child = self.child.lock().await;
        if let Some(entry) = &self.entry
            && child.is_none()
        {
            let entry = entry.canonicalize()?;
            std::fs::write(
                self.state.join("loopback.mjs"),
                include_str!("../../sdk/sandbox/loopback.mjs"),
            )?;
            let process = Command::new(&self.node)
                // Managed servers conventionally listen on 0.0.0.0 inside a container.
                // A local development process must bind its game port to loopback.
                .arg("--import")
                .arg(self.state.join("loopback.mjs"))
                .current_dir(entry.parent().unwrap())
                .arg(&entry)
                .env("PORT", self.port.to_string())
                .env("INFUSER_GAME_ID", id)
                .env("INFUSER_INSTANCE_ID", &instance.attempt)
                .env("INFUSER_API_URL", &self.api)
                .env("INFUSER_CONNECTION_ISSUER", "https://games.example.com")
                .env("INFUSER_DEV", "1")
                .env(
                    "INFUSER_CONNECTION_PUBLIC_KEY",
                    std::fs::read_to_string(self.state.join(crate::connections::PUBLIC_KEY_FILE))?,
                )
                .env(
                    "INFUSER_INSTANCE_TOKEN",
                    crate::connections::instance_token(&self.state, owner, id, &instance.attempt)?,
                )
                .stdin(Stdio::null())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .kill_on_drop(true)
                .spawn()?;
            *child = Some((instance.attempt.clone(), process));
            crate::private_file::replace(
                &self.state.join("backend.pid"),
                child
                    .as_ref()
                    .unwrap()
                    .1
                    .id()
                    .unwrap()
                    .to_string()
                    .as_bytes(),
            )?;
        }
        drop(child);
        self.health(instance, owner, id).await
    }
    async fn health(&self, instance: &Instance, _: &str, _: &str) -> Result<Health> {
        if self.entry.is_some() {
            let mut child = self.child.lock().await;
            let Some((id, process)) = child.as_mut() else {
                return Ok(Health::Missing);
            };
            if id != &instance.attempt || process.try_wait()?.is_some() {
                return Ok(Health::Failed);
            }
        }
        let response = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?
            .get(format!(
                "http://127.0.0.1:{}{}",
                self.port, self.health_path
            ))
            // Match the managed Node health deadline. A single missed probe
            // after readiness ends every session, even on a busy dev laptop.
            .timeout(std::time::Duration::from_secs(3))
            .send()
            .await;
        Ok(if response.is_ok_and(|r| r.status().is_success()) {
            Health::Ready
        } else {
            Health::Starting
        })
    }
    async fn remove(&self, _: &str, _: &Instance, _: &str) -> Result<()> {
        if let Some((_, mut child)) = self.child.lock().await.take() {
            let _ = child.kill().await;
        }
        Ok(())
    }
    async fn web_address(&self, _: &str, _: &Instance, _: &str) -> Result<std::net::SocketAddr> {
        Ok(([127, 0, 0, 1], self.port).into())
    }
}
