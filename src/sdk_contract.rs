//! SDK major selection is independent of daemon releases and wire API majors.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub mod catalog;
use crate::config::TargetRollout;
use catalog::Features;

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

/// Keep the original mandatory set stable as more engines qualify for upgrades.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TargetScope {
    Original,
    BrowserWasm,
    ManagedSessions,
    Deferred(&'static str),
}
impl TargetScope {
    pub(crate) fn deferral(self) -> Option<&'static str> {
        match self {
            Self::Deferred(reason) => Some(reason),
            _ => None,
        }
    }

    pub(crate) fn required(self, policy: TargetRollout) -> bool {
        match self {
            Self::Original => {
                matches!(policy, TargetRollout::Require | TargetRollout::RequireWebV1)
            }
            Self::BrowserWasm | Self::ManagedSessions => policy == TargetRollout::RequireWebV1,
            Self::Deferred(_) => false,
        }
    }

    pub(crate) fn required_by_host(self, contract: &Value) -> bool {
        let rules = &contract["eligibility"];
        contract["required_target"] == 1
            && self.required(
                if rules["version"] == 1 && rules["required_target_scope"] == "web_v1" {
                    TargetRollout::RequireWebV1
                } else {
                    TargetRollout::Require
                },
            )
    }
}

/// Classify the actual export, never the editable engine label on a card.
/// The native manifest is validated separately before publication.
pub(crate) fn target_scope<'a>(
    manifest: &crate::manifest::Manifest,
    files: impl Iterator<Item = &'a str>,
) -> TargetScope {
    export_scope(
        manifest.dedicated_sessions(),
        manifest.multiplayer.is_some()
            || matches!(
                manifest.solo_runtime,
                Some(crate::manifest::SoloRuntime::SharedServer)
            ),
        files,
    )
}

pub(crate) fn export_scope<'a>(
    managed_sessions: bool,
    server_or_multiplayer: bool,
    files: impl Iterator<Item = &'a str>,
) -> TargetScope {
    let (mut wasm, mut godot) = (false, false);
    for path in files {
        if path == infuser_native_protocol::MANIFEST {
            return TargetScope::Deferred(NATIVE_PREVIEW);
        }
        godot |= path.ends_with(".pck");
        wasm |= path.ends_with(".wasm")
            || path.ends_with(".wasm.unityweb")
            || path.ends_with(".wasm.gz")
            || path.ends_with(".wasm.br");
    }
    if managed_sessions {
        TargetScope::ManagedSessions
    } else if server_or_multiplayer {
        TargetScope::Deferred(MULTIPLAYER_PREVIEW)
    } else if wasm && !godot {
        TargetScope::BrowserWasm
    } else {
        TargetScope::Original
    }
}

pub(crate) const NATIVE_PREVIEW: &str = "Keep all exports on the existing SDK until installed Infuser Play is verified for your platforms.";
pub(crate) const MULTIPLAYER_PREVIEW: &str = "Keep the current SDK for peer hosting or servers outside the managed WebSocket session protocol.";
pub(crate) const TARGET_REQUIRED: &str = "SDK 1.0 is required for new games and updates on this host. Use the publisher from this host release or newer. Follow docs/sdk-upgrades.md, preserve existing saves and exports, set sdk.target to 1 in infuser.game.json and run infuser sdk check before publishing.";

/// Library label for the SDK a displayed build targets.
/// Preview majors are not a behavior target, even when both numbers are 1.
pub fn level_label(sdk: Option<&Requirement>) -> String {
    let route = migration(sdk, None);
    let label = if route["status"] == "current" {
        &route["current"]
    } else {
        &route["from"]
    };
    label.as_str().unwrap_or("Legacy").to_owned()
}

/// A preview major isn't a behavior target, even when both numbers are 1.
pub fn migration(sdk: Option<&Requirement>, deferral: Option<&str>) -> Value {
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
    if let Some(reason) = deferral {
        route["status"] = json!("deferred");
        route["reason"] = json!(reason);
    } else {
        route["status"] = json!("available");
    }
    route
}

pub fn target_contract(recommend: bool) -> Value {
    let mut contract = json!({"status":"stable","eligibility":{"version":1,"supported":["original","browser_wasm","managed_sessions"],"required_target_scope":"original"},"native":{"linux-x86_64":{"pipe":1,"status":"preview"}},"targets":[{"target":1,"major":1,"api_major":1}],
        "definitions":["achievements.v1","bests.v1"],"max_definition_bytes":catalog::MAX_BYTES,
        "max_awards":catalog::MAX_AWARDS,"max_bests":catalog::MAX_BESTS});
    if recommend {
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
    // Target 1 receipts hash compact, normalized JSON with recursively sorted
    // object keys. Arrays retain their declared order. Never hash struct layout.
    pub(crate) fn canonical_json(&self) -> String {
        let mut value = serde_json::to_value(self).expect("typed SDK declaration");
        value.sort_all_objects();
        value.to_string()
    }
    pub fn receipt(&self) -> Value {
        let digest = crate::platform::hash(&self.canonical_json());
        let definitions = serde_json::to_value(&self.features).expect("typed features");
        let mut names: Vec<_> = definitions.as_object().unwrap().keys().collect();
        names.sort_unstable();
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
        "avatars.v1",
        "gamepad_layouts.v1",
        "saves.v1",
        "device_settings.v1",
        "cloud_checkpoints.v1",
        "runtime_sessions.v1",
        "presence.v1",
        "launch_intents.v1",
        crate::connections::CAPABILITY,
        crate::dedicated::CAPABILITY,
        crate::dedicated::RECOVERY,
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
    fn target_one_receipt_is_stable() {
        let sdk: Requirement = serde_json::from_value(json!({"target":1,"features":{"achievements.v1":{"items":[{"name":"Won","id":"win"}]}}})).unwrap();
        assert_eq!(
            sdk.canonical_json(),
            r#"{"api_major":1,"features":{"achievements.v1":{"items":[{"hidden":false,"id":"win","name":"Won"}]}},"major":1,"required_capabilities":[],"target":1}"#
        );
        assert_eq!(
            sdk.receipt()["sha256"],
            "45197116f86316ddb89fb1c6b9e5368f77f5f1b86785bc69098728b100fbbdc4"
        );
    }
    #[test]
    fn target_scope_follows_the_export_and_runtime() {
        let mut game:crate::manifest::Manifest = serde_json::from_value(json!({
            "schema_version":1,"app_id":"demo","title":"Demo","play_modes":["solo"],"solo_runtime":"client_only"
        })).unwrap();
        let web = ["index.html", "game.js"];
        assert_eq!(target_scope(&game, web.into_iter()), TargetScope::Original);
        assert_eq!(
            target_scope(&game, ["index.wasm", "index.pck"].into_iter()),
            TargetScope::Original
        );
        for file in ["game.wasm", "Build/web.wasm.unityweb", "Build/web.wasm.br"] {
            assert_eq!(
                target_scope(&game, [file].into_iter()),
                TargetScope::BrowserWasm
            );
        }
        assert_eq!(
            target_scope(&game, [infuser_native_protocol::MANIFEST].into_iter()),
            TargetScope::Deferred(NATIVE_PREVIEW)
        );
        for policy in [
            TargetRollout::Off,
            TargetRollout::Accept,
            TargetRollout::Recommend,
            TargetRollout::Require,
            TargetRollout::RequireWebV1,
        ] {
            let expanded = policy == TargetRollout::RequireWebV1;
            assert_eq!(
                TargetScope::Original.required(policy),
                policy == TargetRollout::Require || expanded
            );
            for case in [TargetScope::BrowserWasm, TargetScope::ManagedSessions] {
                assert_eq!(case.required(policy), expanded);
            }
            for case in [
                TargetScope::Deferred(NATIVE_PREVIEW),
                TargetScope::Deferred(MULTIPLAYER_PREVIEW),
            ] {
                assert!(!case.required(policy));
            }
        }
        game.solo_runtime = Some(crate::manifest::SoloRuntime::SharedServer);
        assert_eq!(
            target_scope(&game, ["index.wasm"].into_iter()),
            TargetScope::Deferred(MULTIPLAYER_PREVIEW)
        );
        assert_eq!(
            target_scope(&game, web.into_iter()),
            TargetScope::Deferred(MULTIPLAYER_PREVIEW)
        );
    }

    #[test]
    fn managed_sessions_include_solo_and_mixed_web_exports_only() {
        for mixed in [false, true] {
            let mut value = json!({"schema_version":1,"app_id":"demo","title":"Demo","play_modes":["solo"],"solo_runtime":"shared_server",
                "server_start":"on_demand","sessions":{"policy":"multiple","max_players_per_session":2},
                "sdk":{"major":1,"api_major":1,"required_capabilities":["identity.v1","runtime_sessions.v1","sessions.v1","connections.websocket.v1"]}});
            if mixed {
                value["play_modes"] = json!(["solo", "multiplayer"]);
                value["solo_runtime"] = json!("client_only");
                value["multiplayer"] = json!({"mode":"dedicated","transport":"websocket","max_players":2,"join_policy":"anytime"});
            }
            let game: crate::manifest::Manifest = serde_json::from_value(value).unwrap();
            game.validate().unwrap();
            assert_eq!(
                target_scope(&game, ["game.wasm"].into_iter()),
                TargetScope::ManagedSessions
            );
            assert_eq!(
                target_scope(&game, [infuser_native_protocol::MANIFEST].into_iter()),
                TargetScope::Deferred(NATIVE_PREVIEW)
            );
        }
    }

    #[test]
    fn level_label_matches_library_upgrade_copy() {
        let target: Requirement = serde_json::from_value(json!({"target":1})).unwrap();
        let preview: Requirement =
            serde_json::from_value(json!({"major":1,"api_major":1})).unwrap();
        assert_eq!(level_label(Some(&target)), "1.0");
        assert_eq!(level_label(Some(&preview)), "Preview v1");
        assert_eq!(level_label(None), "Legacy");
    }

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
