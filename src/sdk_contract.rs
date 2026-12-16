//! SDK major selection is independent of daemon releases and wire API majors.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub mod catalog;
use catalog::Features;
pub const STABLE: bool = cfg!(feature = "sdk-stable");
pub const PILOT: bool = cfg!(feature = "sdk-pilot");

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "Declaration")]
pub struct Requirement {
    pub major: u32,
    pub api_major: u32,
    pub required_capabilities: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<u32>,
    #[serde(skip_serializing_if = "Features::empty")]
    pub features: Features,
}

// Reject an explicit null instead of silently selecting preview defaults.
fn number<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    u32::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    #[serde(default, deserialize_with = "number")]
    major: Option<u32>,
    #[serde(default, deserialize_with = "number")]
    api_major: Option<u32>,
    #[serde(default, deserialize_with = "number")]
    target: Option<u32>,
    #[serde(default)]
    required_capabilities: Vec<String>,
    #[serde(default)]
    features: Features,
}
impl TryFrom<Declaration> for Requirement {
    type Error = anyhow::Error;
    fn try_from(d: Declaration) -> Result<Self> {
        let (major, api_major) = match (d.target, d.major, d.api_major) {
            (None, Some(m), Some(a)) => {
                ensure!(
                    d.features.empty(),
                    "SDK features require an explicit target"
                );
                (m, a)
            }
            (None, _, _) => anyhow::bail!("specify sdk.target or both preview majors"),
            (Some(1), None | Some(1), None | Some(1)) => (1, 1),
            (Some(1), _, _) => anyhow::bail!("target 1 requires SDK and API major 1"),
            (Some(t), _, _) => anyhow::bail!("unsupported SDK target {t}"),
        };
        Ok(Self {
            major,
            api_major,
            target: d.target,
            required_capabilities: d.required_capabilities,
            features: d.features,
        })
    }
}

/// A preview major isn't a behavior target, even when both numbers are 1.
pub fn migration(sdk: Option<&Requirement>, native: bool, unity: bool) -> Value {
    static CATALOG: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../sdk/migrations.json")).expect("SDK migration catalog")
    });
    let current = &CATALOG["version"];
    if sdk
        .and_then(|s| s.target)
        .is_some_and(|t| CATALOG["target"] == t)
    {
        return json!({"status":"current","from":current,"current":current});
    }
    let mut route = CATALOG["sources"][if sdk.is_some() { "preview" } else { "legacy" }].clone();
    route["current"] = current.clone();
    route["target"] = CATALOG["target"].clone();
    if native || unity {
        route["status"] = json!("deferred");
        route["reason"] = json!(if native {
            "Keep all exports on the existing SDK until installed Infuser Play is verified for your platforms."
        } else {
            "Keep the current SDK until the Unity adapter is verified."
        });
    } else {
        route["status"] = json!("available");
    }
    route
}

pub fn target_contract(recommend: bool) -> Value {
    let mut contract = json!({"status":"pilot","native":{"linux-x86_64":{"pipe":1,"status":"preview"}},"targets":[{"target":1,"major":1,"api_major":1}],
        "definitions":["achievements.v1","bests.v1"],"max_definition_bytes":catalog::MAX_BYTES,
        "max_awards":catalog::MAX_AWARDS,"max_bests":catalog::MAX_BESTS});
    if STABLE && recommend {
        contract["status"] = json!("stable");
        contract["recommended_target"] = json!(1);
    }
    contract
}

impl Requirement {
    pub fn verify_host(&self, contract: &Value) -> Result<()> {
        if let Some(target) = self.target {
            ensure!(
                contract["targets"]
                    .as_array()
                    .is_some_and(|targets| targets.iter().any(|v| v["target"] == target
                        && v["major"] == self.major
                        && v["api_major"] == self.api_major)),
                "host cannot retain SDK target {target}. Check the host version and its rollout settings before publishing."
            );
            for name in serde_json::to_value(&self.features)?
                .as_object()
                .unwrap()
                .keys()
            {
                ensure!(
                    contract["definitions"]
                        .as_array()
                        .is_some_and(|items| items.iter().any(|v| v == name)),
                    "host cannot retain {name} definitions"
                );
            }
        }
        Ok(())
    }
    pub fn receipt(&self) -> Value {
        let digest =
            crate::platform::hash(&serde_json::to_string(self).expect("typed SDK declaration"));
        let definitions = serde_json::to_value(&self.features).expect("typed features");
        let names: Vec<_> = definitions.as_object().unwrap().keys().collect();
        json!({"target":self.target,"major":self.major,"api_major":self.api_major,"features":names,"sha256":digest})
    }
    // Keep the original strict declaration readable by compatible catalog writers.
    pub fn preview(&self) -> Self {
        Self {
            target: None,
            features: Features::default(),
            ..self.clone()
        }
    }
    pub fn validate(&self) -> Result<()> {
        self.features.validate()?;
        ensure!(
            self.required_capabilities.len() <= 16,
            "at most 16 SDK capabilities"
        );
        ensure!(
            self.required_capabilities
                .iter()
                .all(|c| !c.is_empty() && c.len() <= 64),
            "invalid SDK capability name"
        );
        ensure!(
            self.required_capabilities
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                == self.required_capabilities.len(),
            "duplicate SDK capabilities"
        );
        Ok(())
    }
    pub fn admit(&self, advertised: &Value) -> Result<()> {
        ensure!(
            advertised["majors"]
                .as_array()
                .is_some_and(|v| v.contains(&json!(self.major))),
            "unsupported SDK major {}; republish with a supported major or upgrade Infuser",
            self.major
        );
        ensure!(
            advertised["api_majors"]
                .as_array()
                .is_some_and(|v| v.contains(&json!(self.api_major))),
            "unsupported game API major {}",
            self.api_major
        );
        for required in &self.required_capabilities {
            ensure!(
                advertised["capabilities"]
                    .as_array()
                    .is_some_and(|v| v.contains(&json!(required))),
                "required capability unavailable: {required}"
            );
        }
        Ok(())
    }
}
pub fn capabilities(relay: bool) -> Value {
    let mut available = vec![
        "identity.v1",
        "gamepad_layouts.v1",
        "saves.v1",
        "device_settings.v1",
        "cloud_checkpoints.v1",
        "runtime_sessions.v1",
        "presence.v1",
        "launch_intents.v1",
        crate::connections::CAPABILITY,
        crate::dedicated::CAPABILITY,
    ];
    if relay {
        available.extend(["peers.webrtc.v1", "peers.rooms.v1"]);
    }
    json!({"status":"preview","majors":[1],"api_majors":[1],"default_major":1,"path":"/_infuser/sdk/v1.js","api_base":"/_infuser/api/v1","capabilities":available,"legacy_path":"/_infuser/sdk.js"})
}
pub fn device_settings() -> Value {
    json!({"version":1,"max_bytes":8192,"max_keys":32,"max_key_length":64})
}
pub fn with_peerjs(relay: bool, peerjs: bool) -> Value {
    let mut value = capabilities(relay);
    if relay && peerjs {
        value["capabilities"]
            .as_array_mut()
            .unwrap()
            .push(json!("peers.peerjs.v1"));
    }
    value
}
pub fn script(manifest: &crate::manifest::Manifest) -> &'static str {
    if manifest.sdk.is_some() {
        "/_infuser/sdk/v1.js"
    } else {
        "/_infuser/sdk.js"
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_settings_are_advertised_with_the_relay_limits() {
        let caps = capabilities(false);
        assert!(
            caps["capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!("device_settings.v1"))
        );
        assert_eq!(
            device_settings(),
            json!({"version":1,"max_bytes":8192,"max_keys":32,"max_key_length":64})
        );
    }
}
