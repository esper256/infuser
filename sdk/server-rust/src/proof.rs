use crate::{Player, Request};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Clone, Deserialize, PartialEq, Eq)]
pub(crate) struct Scope {
    pub app_id: String,
    pub deployment_id: Option<String>,
    pub instance_id: String,
    pub build_id: String,
    pub group_id: String,
}

#[derive(Deserialize)]
pub(crate) struct Proof {
    iss: String,
    aud: String,
    iat: u64,
    exp: u64,
    #[serde(flatten)]
    scope: Scope,
    #[serde(flatten)]
    pub player: Player,
    pub connection_id: String,
    pub seat_id: Option<String>,
    pub request: Request,
}

pub(crate) struct Verifier {
    key: [u8; 32],
    issuer: String,
    seen: BTreeMap<String, u64>,
}
impl Verifier {
    pub fn new(key: &str, issuer: String) -> Result<Self> {
        let key = B64
            .decode(key)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid public key"))?;
        ensure!(
            issuer.starts_with("https://") && issuer.len() > 8,
            "invalid issuer"
        );
        Ok(Self {
            key,
            issuer,
            seen: BTreeMap::new(),
        })
    }
    pub fn verify(&mut self, raw: &str, scope: &Scope, now: u64) -> Result<Proof> {
        ensure!(raw.len() <= 8192);
        let (input, signature) = raw.rsplit_once('.').context("missing proof")?;
        let (header, payload) = input.split_once('.').context("missing claims")?;
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, self.key)
            .verify(input.as_bytes(), &B64.decode(signature)?)
            .map_err(|_| anyhow::anyhow!("invalid proof"))?;
        let header: serde_json::Value = serde_json::from_slice(&B64.decode(header)?)?;
        ensure!(
            header["typ"] == "infuser-connection+jwt"
                && header["alg"] == "EdDSA"
                && header["v"] == 1
        );
        let p: Proof = serde_json::from_slice(&B64.decode(payload)?)?;
        ensure!(
            p.iss == self.issuer
                && p.aud == "infuser-server-connection"
                && &p.scope == scope
                && p.iat <= now
                && p.exp > now
                && p.exp - p.iat <= 60
        );
        ensure!(
            !p.player.name.is_empty()
                && !p.player.player_id.is_empty()
                && !p.player.launch_id.is_empty()
        );
        ensure!(
            !p.connection_id.is_empty()
                && p.connection_id.len() <= 128
                && p.connection_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        );
        self.seen.retain(|_, expiry| *expiry > now);
        ensure!(self.seen.len() < 4096 && !self.seen.contains_key(&p.connection_id));
        self.seen.insert(p.connection_id.clone(), p.exp);
        Ok(p)
    }
}
