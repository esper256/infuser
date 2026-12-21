//! Session coordinator client. Only the trusted, private loopback relay is supported.
use crate::{
    Control, Denial,
    proof::{Scope, Verifier},
};
use anyhow::{Context, Result, ensure};
use reqwest::{Client, Method};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Deserialize, PartialEq, Eq)]
pub(crate) struct Socket {
    pub path: String,
    pub protocols: Vec<String>,
    pub max_message_bytes: usize,
}

#[derive(Default, Deserialize)]
pub(crate) struct Limits {
    #[serde(default)]
    pub discovery_versions: Vec<u32>,
}
#[derive(Deserialize)]
pub(crate) struct Registration {
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub recovery_seconds: u64,
    #[serde(default)]
    results_v1: bool,
    pub scope: Scope,
    pub connection: Socket,
    token: String,
    expires_at: u64,
    coordinator: String,
    draining: bool,
}

pub(crate) struct Api {
    client: Client,
    bootstrap: String,
    app: String,
    instance: String,
    deployment: String,
    pub verifier: Verifier,
    registered: Option<Registration>,
    results: tokio::sync::watch::Sender<Option<String>>,
    pub state: Control,
    pub retired: bool,
    seq: u64,
}

const URL: &str = "http://127.0.0.1:7777";
// Retained seats follow token renewals without borrowing the game loop.
#[derive(Clone)]
pub(crate) struct Reporter {
    client: Client,
    token: tokio::sync::watch::Receiver<Option<String>>,
    connection: String,
}
impl Reporter {
    pub async fn put(&self, batch: Value) -> Result<bool> {
        let Some(token) = self.token.borrow().clone() else {
            return Ok(false);
        };
        let response = self
            .client
            .put(format!(
                "{URL}/api/server/v1/connections/{}/result",
                self.connection
            ))
            .bearer_auth(token)
            .json(&batch)
            .send()
            .await?;
        ensure!(
            response.status() == reqwest::StatusCode::OK,
            "result rejected ({})",
            response.status()
        );
        Ok(true)
    }
}
impl Api {
    pub fn reporter(&self, connection: &str) -> Reporter {
        Reporter {
            client: self.client.clone(),
            token: self.results.subscribe(),
            connection: connection.into(),
        }
    }

    pub fn from_env() -> Result<Option<Self>> {
        let fields = [
            "GAME_ID",
            "INSTANCE_ID",
            "DEPLOYMENT_ID",
            "INSTANCE_TOKEN",
            "CONNECTION_PUBLIC_KEY",
            "CONNECTION_ISSUER",
            "API_URL",
        ];
        if fields
            .iter()
            .all(|k| env::var_os(format!("INFUSER_{k}")).is_none())
        {
            return Ok(None); // Health-only readiness probe.
        }
        let get = |key: &str| {
            env::var(format!("INFUSER_{key}"))
                .ok()
                .filter(|v| !v.is_empty())
                .with_context(|| format!("missing INFUSER_{key}"))
        };
        ensure!(
            get("API_URL")? == URL,
            "expected Infuser executable gateway"
        );
        Ok(Some(Self {
            client: Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_millis(1500))
                .build()?,
            app: get("GAME_ID")?,
            instance: get("INSTANCE_ID")?,
            deployment: get("DEPLOYMENT_ID")?,
            bootstrap: get("INSTANCE_TOKEN")?,
            verifier: Verifier::new(&get("CONNECTION_PUBLIC_KEY")?, get("CONNECTION_ISSUER")?)?,
            registered: None,
            results: tokio::sync::watch::channel(None).0,
            retired: false,
            state: Control::Stopping,
            seq: 0,
        }))
    }

    pub fn registration(&self) -> Result<&Registration> {
        self.registered
            .as_ref()
            .filter(|r| r.expires_at > now())
            .context("registration expired")
    }
    async fn fetch(
        &self,
        token: &str,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value)> {
        let mut request = self
            .client
            .request(method, format!("{URL}/api/server/v1/{path}"))
            .bearer_auth(token);
        if let Some(data) = body {
            request = request.json(data);
        }
        let mut response = request.send().await?;
        let status = response.status().as_u16();
        if status == 401 {
            return Ok((401, Value::Null));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(bytes.len() + chunk.len() <= 262144);
            bytes.extend_from_slice(&chunk);
        }
        Ok((status, serde_json::from_slice(&bytes)?))
    }
    pub async fn register(&mut self, force: bool) -> Result<()> {
        ensure!(!self.retired, "retired instance");
        if !force
            && self
                .registered
                .as_ref()
                .is_some_and(|r| r.expires_at > now() + 30)
        {
            return Ok(());
        }
        let body = json!({"app_id":self.app,"instance_id":self.instance});
        let (status, value) = self
            .fetch(&self.bootstrap, Method::POST, "register", Some(&body))
            .await?;
        if status == 401 {
            self.retired = true;
        }
        ensure!(status == 200);
        self.install(value, now())
    }
    fn install(&mut self, value: Value, time: u64) -> Result<()> {
        let expiry = value["scope"]["exp"].as_u64();
        let reg: Registration = serde_json::from_value(value)?;
        let scope = &reg.scope;
        ensure!(
            matches!(reg.recovery_seconds, 0 | 300)
                && scope.app_id == self.app
                && scope.instance_id == self.instance
                && scope.deployment_id.as_ref().unwrap_or(&scope.app_id) == &self.deployment
                && !scope.group_id.is_empty()
                && !scope.build_id.is_empty()
                && reg.expires_at > time
                && expiry == Some(reg.expires_at)
                && !reg.token.is_empty()
                && !reg.coordinator.is_empty()
                && (1024..=1048576).contains(&reg.connection.max_message_bytes)
        );
        if let Some(old) = self.registered.as_ref() {
            ensure!(
                old.recovery_seconds == reg.recovery_seconds
                    && old.scope == reg.scope
                    && old.connection == reg.connection,
                "server scope changed"
            );
            if old.coordinator != reg.coordinator {
                self.seq = 0;
            }
        }
        if reg.draining {
            self.state = Control::Draining;
        }
        self.results
            .send_replace(reg.results_v1.then(|| reg.token.clone()));
        self.registered = Some(reg);
        Ok(())
    }

    // A 401 can renew against a coordinator without discovery support.
    async fn send_registered(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value)> {
        let auth = self.registration()?;
        if !auth.limits.discovery_versions.contains(&1)
            && let Some(body) = body
            && (body["session"].get("discovery").is_some()
                || body["sessions"]
                    .as_array()
                    .is_some_and(|rooms| rooms.iter().any(|r| r.get("discovery").is_some())))
        {
            let mut stripped = body.clone();
            if let Some(room) = stripped.get_mut("session").and_then(Value::as_object_mut) {
                room.remove("discovery");
            }
            if let Some(rooms) = stripped.get_mut("sessions").and_then(Value::as_array_mut) {
                for room in rooms.iter_mut().filter_map(Value::as_object_mut) {
                    room.remove("discovery");
                }
            }
            return self.fetch(&auth.token, method, path, Some(&stripped)).await;
        }
        self.fetch(&auth.token, method, path, body).await
    }
    async fn request(
        &mut self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value)> {
        self.register(false).await?;
        let reply = self.send_registered(method.clone(), path, body).await?;
        if reply.0 != 401 {
            return Ok(reply);
        }
        self.register(true).await?;
        self.send_registered(method, path, body).await
    }
    pub async fn control(&mut self) -> Result<Control> {
        let (status, body) = self.request(Method::GET, "control", None).await?;
        ensure!(status == 200 && body["instance_id"] == self.instance);
        if body["coordinator"] != self.registration()?.coordinator {
            self.register(true).await?;
            ensure!(body["coordinator"] == self.registration()?.coordinator);
        }
        self.state = serde_json::from_value(body["state"].clone())?;
        Ok(self.state)
    }

    pub async fn report(&mut self, rooms: &[Value], seats: &Value) -> Result<Vec<String>> {
        for _ in 0..2 {
            self.register(false).await?;
            self.seq += 1;
            let mut data = json!({"coordinator":self.registration()?.coordinator,"seq":self.seq,"sessions":rooms});
            if self.registration()?.recovery_seconds > 0 {
                data["seats"] = seats.clone();
            }
            let (status, response) = match self.request(Method::PUT, "sessions", Some(&data)).await
            {
                Ok(result) => result,
                Err(_) => self.request(Method::PUT, "sessions", Some(&data)).await?,
            };
            if status == 409 && response["error"]["code"] == "coordinator_restarted" {
                self.register(true).await?;
                continue;
            }
            ensure!(status == 200 && response["coordinator"] == self.registration()?.coordinator);
            self.seq = self
                .seq
                .max(response["seq"].as_u64().context("missing sequence")?);
            if response["accepted"] == true {
                return Ok(serde_json::from_value(
                    response
                        .get("release_seats")
                        .cloned()
                        .unwrap_or_else(|| json!([])),
                )?);
            }
        }
        anyhow::bail!("session report failed")
    }

    pub async fn confirm(&mut self, id: &str, body: &Value) -> Result<(), Denial> {
        let path = format!("connections/{id}/admission");
        // The host accepts exactly one immutable decision. Retry a lost
        // response once with the identical body. Never reverse that decision.
        let response = match self.request(Method::POST, &path, Some(body)).await {
            Ok(reply) => reply,
            Err(_) => self
                .request(Method::POST, &path, Some(body))
                .await
                .map_err(|_| Denial::AdmissionRejected)?,
        };
        match response {
            (200, value) if value["accepted"] == true => Ok(()),
            (409 | 429, value) => {
                let code = serde_json::from_value(value["error"]["code"].clone())
                    .map_err(|_| Denial::AdmissionRejected)?;
                let _ = self
                    .request(Method::POST, &path, Some(&json!({"error":code})))
                    .await;
                Err(code)
            }
            _ => Err(Denial::AdmissionRejected),
        }
    }
}

#[cfg(test)]
pub(crate) fn fixture() -> (Api, Value) {
    let api = Api {
        client: Client::new(),
        app: "pond".into(),
        instance: "instance".into(),
        deployment: "away".into(),
        bootstrap: "bootstrap".into(),
        verifier: Verifier::new(&"A".repeat(43), "https://games.example.test".into()).unwrap(),
        registered: None,
        results: tokio::sync::watch::channel(None).0,
        retired: false,
        state: Control::Running,
        seq: 0,
    };
    let exp = now() + 120;
    (
        api,
        json!({"scope":{"app_id":"pond","instance_id":"instance","deployment_id":"away","group_id":"group","build_id":"build","exp":exp},
    "connection":{"path":"/","protocols":[],"max_message_bytes":1024},"coordinator":"first","draining":false,"expires_at":exp,"token":"first"}),
    )
}

#[test]
fn renewal_pins_every_identity_field_and_resets_only_on_epoch_change() {
    let (mut api, mut value) = fixture();
    api.install(value.clone(), now()).unwrap();
    api.seq = 5;
    for field in [
        "app_id",
        "instance_id",
        "deployment_id",
        "group_id",
        "build_id",
    ] {
        let mut changed = value.clone();
        changed["scope"][field] = json!("different");
        assert!(api.install(changed, now()).is_err());
    }
    value["token"] = json!("refreshed");
    api.install(value.clone(), now()).unwrap();
    assert_eq!(api.seq, 5);
    value["coordinator"] = json!("restarted");
    api.install(value.clone(), now()).unwrap();
    assert_eq!(api.seq, 0);
    value["scope"]["exp"] = json!(0);
    assert!(api.install(value, now()).is_err());
}
