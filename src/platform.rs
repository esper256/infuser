//! Small persistent platform store. SQLite transactions also coordinate operator CLI edits.
use crate::{
    config::{Config, Game},
    controller::now,
    manifest::Manifest,
    store::secret,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Mutex,
};
mod activity;
pub(crate) mod progress;
pub(crate) mod storage_lifecycle;
pub(crate) use activity::{SessionEnded, denied};
pub(crate) mod channels;
mod chat;
pub mod deployments;
pub mod gifts;
pub mod groups;
pub mod house_calls;
pub mod identity;
pub mod member_link;
mod metadata;
pub(crate) mod releases;
pub mod screenshots;
pub mod visits;
pub use metadata::{GameMetadata, MetadataUpdate};

pub fn hash(value: &str) -> String {
    Sha256::digest(value.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Member {
    pub name: String,
    pub admin: bool,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(default)]
    pub avatar_prompt_seen: bool,
    #[serde(default)]
    pub limited_communication: bool,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Credential {
    pub app: String,
    pub role: String,
    pub label: String,
    pub hash: String,
    #[serde(default)]
    pub owner: Option<String>,
    /// Unix seconds. Missing on credentials stored before this field existed.
    #[serde(default)]
    pub created: Option<u64>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct SetupClaim {
    pub app: String,
    pub owner: String,
    pub label: String,
    pub expires: u64,
}
/// How long a consumed setup code stays distinguishable from one that never existed.
pub const SETUP_TOMBSTONE_SECONDS: u64 = 30 * 24 * 60 * 60;

/// App id for a consumed code, when the caller presented that code's hash and the
/// tombstone is still inside the retention window. The token itself is not stored.
pub(crate) fn consumed_setup_app(
    tx: &Transaction<'_>,
    token_hash: &str,
    time: u64,
) -> Result<Option<String>> {
    let cutoff = time.saturating_sub(SETUP_TOMBSTONE_SECONDS);
    tx.query_row(
        "SELECT app FROM setup_claim_tombstones WHERE token_hash=?1 AND consumed>?2",
        params![token_hash, cutoff],
        |row| row.get(0),
    )
    .optional()
    .map_err(Into::into)
}

pub(crate) fn remember_consumed_setup(
    tx: &Transaction<'_>,
    token_hash: &str,
    app: &str,
    time: u64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO setup_claim_tombstones(token_hash, app, consumed) VALUES(?1, ?2, ?3)",
        params![token_hash, app, time],
    )?;
    Ok(())
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Build {
    pub manifest: Manifest,
    pub server: Option<Game>,
    pub spa: bool,
    pub cross_origin_isolation: bool,
    pub ready: bool,
    pub created: u64,
    pub files: std::sync::Arc<BTreeMap<String, u64>>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct App {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication: Option<String>,
    pub build: String,
    pub updated: u64,
    #[serde(default = "listed")]
    pub listed: bool,
}
impl App {
    pub fn update_id(&self, deployment: &str) -> String {
        match &self.publication {
            Some(id) => format!("{deployment}.{id}"),
            None => format!("{deployment}.legacy.{}-{}", self.build, self.updated),
        }
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingPromotion {
    pub build: String,
    pub listed: bool,
    pub queued_at: u64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_sdk_downgrade: bool,
    /// Retain the candidate for explicit retry without blocking the live game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
}
fn listed() -> bool {
    true
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Launch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guest_number: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<crate::launch_intent::Intent>,
    pub app: String,
    pub build: String,
    pub email: String,
    pub guest: bool,
    pub host: String,
    pub token_hash: String,
    pub exchanged: bool,
    pub expires: u64,
    #[serde(default)]
    pub ended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_reason: Option<LaunchEnd>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub library_session: String,
    pub grant_expires: u64,
    pub seen: u64,
    pub lease_id: Option<String>,
    pub lease_token: Option<String>,
    /// Unpublished beta play. Saves and presence stay off the live game.
    #[serde(default, skip_serializing_if = "is_false")]
    pub beta: bool,
}
fn is_false(value: &bool) -> bool {
    !*value
}
/// One unpublished build the uploading member can play before everyone else.
#[derive(Clone, Serialize, Deserialize)]
pub struct Beta {
    pub build: String,
    pub owner: String,
    pub updated: u64,
}
/// What an app's held build is. Every visibility and launch gate uses this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BetaKind {
    /// The game's only build. It has never been published.
    New,
    /// A held build beside a live game, including one an admin has hidden.
    Update,
    None,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchEnd {
    SignedOut,
    Unpublished,
    BuildRemoved,
    DeviceUnpaired,
    VisitEnded,
    AccessRevoked,
    ProfileDisabled,
    Stale,
    MissingToken,
    Unknown,
    WrongHost,
    Unexchanged,
    Ended,
}
impl LaunchEnd {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::SignedOut => "You signed out of the Library in this browser.",
            Self::Unpublished => "This game was removed from the Library.",
            Self::BuildRemoved => "This version of the game was removed.",
            Self::DeviceUnpaired => "This device was disconnected from Infuser Play.",
            Self::VisitEnded => "This visit has ended.",
            Self::AccessRevoked => "You no longer have access to this game.",
            Self::ProfileDisabled => "Your profile is turned off.",
            Self::Stale => "This game session expired after seven days of inactivity.",
            Self::MissingToken => "This browser no longer has a play session for this game.",
            Self::WrongHost | Self::Unexchanged => "This play link is no longer valid.",
            Self::Unknown | Self::Ended => "Infuser no longer recognizes this play session.",
        }
    }
}
pub const STALE: u64 = 7 * 24 * 60 * 60;

impl Launch {
    pub(crate) fn display_name(&self, data: &Data) -> String {
        if self.guest {
            self.guest_number
                .map_or_else(|| "Guest".into(), |number| format!("Guest {number}"))
        } else {
            data.members[&self.email].name.clone()
        }
    }

    pub fn authorized(&self, time: u64) -> bool {
        self.exchanged && !self.ended && self.seen.saturating_add(STALE) > time
    }

    pub fn live(&self, time: u64) -> bool {
        !self.ended && self.expires > time
    }

    pub fn end(&mut self, time: u64, reason: LaunchEnd) {
        if self.ended {
            return;
        }
        self.end_reason = Some(reason);
        self.ended = true;
        self.expires = time;
        self.grant_expires = 0;
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Reaction {
    pub emoji: String,
    pub text: String,
    pub updated: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<String>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Data {
    #[serde(skip)]
    pub(crate) sdk_art_bytes: u64,
    #[serde(skip)]
    pub deployments: BTreeMap<String, deployments::Deployment>,
    #[serde(skip)]
    pub visits: BTreeMap<String, visits::Visit>,
    #[serde(skip)]
    pub gifts: gifts::Records,
    #[serde(skip)]
    pub server_builds: BTreeMap<String, crate::server_package::Job>,
    #[serde(skip)]
    pub groups: groups::Groups,
    #[serde(skip)]
    pub metadata: BTreeMap<String, GameMetadata>,
    #[serde(skip)]
    pub game_urls: BTreeMap<String, crate::game_urls::GameUrl>,
    #[serde(default)]
    pub pending_promotions: BTreeMap<String, PendingPromotion>,
    #[serde(default)]
    pub tags: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub setup_claims: BTreeMap<String, SetupClaim>,
    #[serde(default)]
    pub owners: BTreeMap<String, String>,
    // Ordered display credits only; never grants publishing or ownership rights.
    #[serde(default)]
    pub author_credits: BTreeMap<String, Vec<String>>,
    // The renamed catalog field deliberately makes pre-genesis binaries refuse
    // this state rather than interpret profiles as login email identities.
    #[serde(rename = "profiles", alias = "members")]
    pub members: BTreeMap<String, Member>,
    #[serde(default)]
    pub identities: identity::Identities,
    #[serde(default)]
    pub identity_version: u32,
    pub credentials: BTreeMap<String, Credential>,
    pub apps: BTreeMap<String, App>,
    /// Opt-in unpublished builds. Absent unless someone asked for a beta.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub betas: BTreeMap<String, Beta>,
    // Admin hides survive publication, including updates already queued.
    #[serde(default)]
    pub admin_hidden_apps: BTreeSet<String>,
    pub builds: BTreeMap<String, Build>,
    pub launches: BTreeMap<String, Launch>,
    pub presence: BTreeMap<String, u64>,
    pub reactions: BTreeMap<String, BTreeMap<String, Reaction>>,
}
impl Data {
    /// `New` is an unpublished game whose active build is the held beta.
    pub fn beta_kind(&self, app: &str) -> BetaKind {
        let Some(beta) = self.betas.get(app) else {
            return BetaKind::None;
        };
        match self.apps.get(app) {
            Some(game)
                if game.build == beta.build && game.publication.is_none() && !game.listed =>
            {
                BetaKind::New
            }
            Some(_) => BetaKind::Update,
            None => BetaKind::None,
        }
    }

    /// The held build whenever a beta record exists, including one left without an app row.
    pub fn held_build<'a>(&'a self, app: &str) -> Option<&'a str> {
        self.betas.get(app).map(|beta| beta.build.as_str())
    }

    pub fn beta_owner(&self, app: &str, email: &str) -> bool {
        self.betas.get(app).is_some_and(|beta| beta.owner == email)
    }

    pub fn launch_is_beta(&self, launch: &Launch) -> bool {
        launch.beta || self.held_build(&launch.app) == Some(launch.build.as_str())
    }

    /// Cloud saves for a beta launch never share the published player/app key.
    pub fn save_app(&self, launch: &Launch) -> String {
        if self.launch_is_beta(launch) {
            format!("{}#beta", launch.runtime_id())
        } else {
            launch.runtime_id().to_owned()
        }
    }
}
pub(crate) fn delete_beta_saves(tx: &Transaction<'_>, app: &str) -> Result<()> {
    progress::clear_beta(tx, app)?;
    let key = format!("{app}#beta");
    tx.execute("DELETE FROM saves WHERE app=?1", [&key])?;
    crate::cloud::delete_app(tx, &key)?;
    Ok(())
}
/// Drop private beta saves whose beta record is gone, including after a rollback
/// that forgot the `betas` map.
pub(crate) fn purge_orphaned_beta_saves(
    tx: &Transaction<'_>,
    betas: &BTreeMap<String, Beta>,
) -> Result<()> {
    let mut statement = tx.prepare(
        "SELECT app FROM saves WHERE app LIKE '%#beta'
         UNION SELECT app FROM cloud_heads WHERE app LIKE '%#beta'
         UNION SELECT app FROM cloud_revisions WHERE app LIKE '%#beta'",
    )?;
    let namespaced: Vec<String> = statement
        .query_map([], |row| row.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    drop(statement);
    for namespaced in namespaced {
        let Some(app) = namespaced.strip_suffix("#beta") else {
            continue;
        };
        if !betas.contains_key(app) {
            delete_beta_saves(tx, app)?;
        }
    }
    Ok(())
}
// Side tables preserve declarations across compatible binary rollbacks. The
// identity genesis is a deliberate lower bound: pre-genesis daemons cannot read
// the renamed profiles field and must never write this catalog again.
fn side_document(c: &Connection, table: &str, empty: &str) -> Result<String> {
    ensure!(
        table
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_'),
        "invalid side table"
    );
    let present: i64 = c.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [table],
        |row| row.get(0),
    )?;
    if present == 0 {
        return Ok(empty.to_owned());
    }
    Ok(c.query_row(
        &format!("SELECT data FROM \"{table}\" WHERE id=1"),
        [],
        |row| row.get(0),
    )
    .optional()?
    .unwrap_or_else(|| empty.to_owned()))
}
pub(crate) fn decode_catalog(c: &Connection, raw: &str) -> Result<Data> {
    let mut data: Data = serde_json::from_str(raw)?;
    ensure!(
        data.identity_version <= identity::VERSION,
        "unsupported identity state version; do not downgrade"
    );
    if data.identity_version > 0 {
        ensure!(
            data.members
                .keys()
                .all(|key| data.identities.profiles.contains_key(key)),
            "identity catalog is incomplete; restore a healthy backup rather than recreating accounts"
        );
    }
    let mut jobs = c.prepare("SELECT build_key,declaration FROM server_builds")?;
    for row in jobs.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (key, declaration) = row?;
        data.server_builds
            .insert(key, serde_json::from_str(&declaration)?);
    }
    data.metadata = metadata::read(c)?;
    let policy: String = c.query_row("SELECT data FROM private_groups WHERE id=1", [], |r| {
        r.get(0)
    })?;
    data.groups = serde_json::from_str(&policy)?;
    let raw: String = c.query_row("SELECT data FROM deployments WHERE id=1", [], |r| r.get(0))?;
    data.deployments = serde_json::from_str(&raw)?;
    data.visits = serde_json::from_str(&side_document(c, "visits", "{}")?)?;
    data.gifts = serde_json::from_str(&side_document(
        c,
        "gifts",
        &serde_json::to_string(&gifts::Records::default())?,
    )?)?;
    let mut statement = c.prepare("SELECT app,declaration FROM game_urls")?;
    for row in statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (app, declaration) = row?;
        data.game_urls
            .insert(app, serde_json::from_str(&declaration)?);
    }
    let mut portraits = c.prepare("SELECT build_key FROM portrait_builds")?;
    for key in portraits.query_map([], |row| row.get::<_, String>(0))? {
        if let Some(build) = data.builds.get_mut(&key?) {
            build.manifest.orientation = crate::manifest::Orientation::Portrait;
        }
    }
    let mut native_res = c.prepare("SELECT build_key FROM native_resolution_builds")?;
    for key in native_res.query_map([], |row| row.get::<_, String>(0))? {
        if let Some(build) = data.builds.get_mut(&key?) {
            build.manifest.resolution = crate::manifest::Resolution::Native;
        }
    }
    let mut managed_res = c.prepare("SELECT build_key FROM game_managed_resolution_builds")?;
    for key in managed_res.query_map([], |row| row.get::<_, String>(0))? {
        if let Some(build) = data.builds.get_mut(&key?) {
            build.manifest.resolution = crate::manifest::Resolution::GameManaged;
        }
    }
    let mut statement = c.prepare("SELECT build_key,declaration FROM sdk_manifests")?;
    for row in statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (key, declaration) = row?;
        if let Some(build) = data.builds.get_mut(&key) {
            build.manifest.sdk = Some(serde_json::from_str(&declaration)?);
        }
    }
    // The read-only timeline CLI can inspect a pre-pilot installation.
    if c.table_exists(None, "sdk_targets")? {
        data.sdk_art_bytes = progress::art_bytes(c)?;
        let mut targets = c.prepare("SELECT build_key,declaration FROM sdk_targets")?;
        for row in
            targets.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        {
            let (key, raw) = row?;
            let sdk: crate::sdk_contract::Requirement = serde_json::from_str(&raw)?;
            sdk.validate()?;
            let build = data
                .builds
                .get_mut(&key)
                .context("SDK target without a build")?;
            ensure!(
                sdk.target.is_some()
                    && serde_json::to_value(&build.manifest.sdk)?
                        == serde_json::to_value(sdk.preview())?,
                "inconsistent SDK declarations for {key}"
            );
            build.manifest.sdk = Some(sdk);
        }
    }
    let mut statement = c.prepare("SELECT build_key,declaration FROM cloud_manifests")?;
    for row in statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (key, declaration) = row?;
        if let Some(build) = data.builds.get_mut(&key) {
            build.manifest.cloud_saves = Some(serde_json::from_str(&declaration)?);
        }
    }
    let mut statement = c.prepare("SELECT build_key,server_start FROM runtime_manifests")?;
    for row in statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (key, declaration) = row?;
        if let Some(build) = data.builds.get_mut(&key) {
            build.manifest.server_start = Some(serde_json::from_str(&declaration)?);
        }
    }
    let mut statement = c.prepare("SELECT build_key,declaration FROM intent_manifests")?;
    for row in statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (key, declaration) = row?;
        if let Some(build) = data.builds.get_mut(&key) {
            build.manifest.launch_intents = serde_json::from_str(&declaration)?;
        }
    }
    let mut statement = c.prepare("SELECT build_key,declaration FROM dedicated_manifests")?;
    for row in statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (key, declaration) = row?;
        if let Some(build) = data.builds.get_mut(&key) {
            let value: serde_json::Value = serde_json::from_str(&declaration)?;
            build.manifest.sessions = serde_json::from_value(value["sessions"].clone())?;
            build.manifest.server_connection =
                serde_json::from_value(value["server_connection"].clone())?;
        }
    }
    data.initialize_identities()?;
    Ok(data)
}
fn encode_catalog(tx: &Transaction<'_>, data: &mut Data) -> Result<String> {
    data.initialize_identities()?;
    data.identity_version = identity::VERSION;
    tx.execute(
        "UPDATE deployments SET data=?1 WHERE id=1",
        [serde_json::to_string(&data.deployments)?],
    )?;
    tx.execute(
        "UPDATE visits SET data=?1 WHERE id=1",
        [serde_json::to_string(&data.visits)?],
    )?;
    tx.execute(
        "UPDATE gifts SET data=?1 WHERE id=1",
        [serde_json::to_string(&data.gifts)?],
    )?;
    for (key, job) in &data.server_builds {
        tx.execute("INSERT INTO server_builds(build_key,declaration) VALUES(?1,?2) ON CONFLICT(build_key) DO UPDATE SET declaration=excluded.declaration WHERE declaration!=excluded.declaration",params![key,serde_json::to_string(job)?])?;
    }
    let job_keys = {
        let mut stmt = tx.prepare("SELECT build_key FROM server_builds")?;
        stmt.query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for key in job_keys {
        if !data.server_builds.contains_key(&key) {
            tx.execute("DELETE FROM server_builds WHERE build_key=?1", [key])?;
        }
    }
    tx.execute(
        "UPDATE private_groups SET data=?1 WHERE id=1",
        [serde_json::to_string(&data.groups)?],
    )?;
    let mut value = serde_json::to_value(&*data)?;
    for (app, url) in &data.game_urls {
        tx.execute("INSERT INTO game_urls(app,declaration) VALUES(?1,?2) ON CONFLICT(app) DO UPDATE SET declaration=excluded.declaration WHERE declaration!=excluded.declaration",params![app,serde_json::to_string(url)?])?;
    }
    // Keep the strict legacy manifest readable by rollback binaries. Only
    // portrait builds need a record because landscape is the original layout.
    let mut portraits = Vec::new();
    let mut native_resolutions = Vec::new();
    let mut game_managed_resolutions = Vec::new();
    for (key, build) in &data.builds {
        if build.manifest.orientation == crate::manifest::Orientation::Portrait {
            portraits.push(key);
        }
        match build.manifest.resolution {
            crate::manifest::Resolution::Native => native_resolutions.push(key),
            crate::manifest::Resolution::GameManaged => game_managed_resolutions.push(key),
            crate::manifest::Resolution::Hd => {}
        }
        if build.manifest.sessions.is_some() || build.manifest.server_connection.is_some() {
            let declaration = serde_json::json!({"sessions":build.manifest.sessions,"server_connection":build.manifest.server_connection});
            tx.execute("INSERT INTO dedicated_manifests(build_key,declaration) VALUES(?1,?2) ON CONFLICT(build_key) DO UPDATE SET declaration=excluded.declaration WHERE declaration!=excluded.declaration", params![key, declaration.to_string()])?;
        }
        for field in ["sessions", "server_connection", "orientation", "resolution"] {
            value["builds"][key]["manifest"]
                .as_object_mut()
                .unwrap()
                .remove(field);
        }
        if let Some(sdk) = &build.manifest.sdk {
            tx.execute("INSERT INTO sdk_manifests(build_key,declaration) VALUES(?1,?2) ON CONFLICT(build_key) DO UPDATE SET declaration=excluded.declaration WHERE declaration!=excluded.declaration",params![key,serde_json::to_string(&sdk.preview())?])?;
            if sdk.target.is_some() {
                // Preserve the original write format for earlier readers.
                let raw = serde_json::to_string(sdk)?;
                let inserted = tx.execute(
                    "INSERT OR IGNORE INTO sdk_targets(build_key,declaration) VALUES(?1,?2)",
                    params![key, raw],
                )?;
                if inserted == 0 {
                    let stored: String = tx.query_row(
                        "SELECT declaration FROM sdk_targets WHERE build_key=?1",
                        [key],
                        |r| r.get(0),
                    )?;
                    // Compare equivalent declarations without rewriting their bytes.
                    ensure!(
                        stored == raw
                            || serde_json::from_str::<crate::sdk_contract::Requirement>(&stored)?
                                .canonical_json()
                                == sdk.canonical_json(),
                        "SDK targets are immutable"
                    );
                }
            }
        }
        value["builds"][key]["manifest"]
            .as_object_mut()
            .unwrap()
            .remove("sdk");
        if !build.manifest.launch_intents.is_empty() {
            tx.execute("INSERT INTO intent_manifests(build_key,declaration) VALUES(?1,?2) ON CONFLICT(build_key) DO UPDATE SET declaration=excluded.declaration WHERE declaration!=excluded.declaration",params![key,serde_json::to_string(&build.manifest.launch_intents)?])?;
        }
        value["builds"][key]["manifest"]
            .as_object_mut()
            .unwrap()
            .remove("launch_intents");
        if let Some(declaration) = &build.manifest.server_start {
            tx.execute("INSERT INTO runtime_manifests(build_key,server_start) VALUES(?1,?2) ON CONFLICT(build_key) DO UPDATE SET server_start=excluded.server_start WHERE server_start!=excluded.server_start",params![key,serde_json::to_string(declaration)?])?;
        }
        value["builds"][key]["manifest"]
            .as_object_mut()
            .unwrap()
            .remove("server_start");
        if let Some(declaration) = &build.manifest.cloud_saves {
            tx.execute("INSERT INTO cloud_manifests(build_key,declaration) VALUES(?1,?2) ON CONFLICT(build_key) DO UPDATE SET declaration=excluded.declaration WHERE declaration!=excluded.declaration",params![key,serde_json::to_string(declaration)?])?;
        }
        value["builds"][key]["manifest"]
            .as_object_mut()
            .unwrap()
            .remove("cloud_saves");
    }
    let portraits = serde_json::to_string(&portraits)?;
    tx.execute(
        "DELETE FROM portrait_builds WHERE build_key NOT IN (SELECT value FROM json_each(?1))",
        [&portraits],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO portrait_builds SELECT value FROM json_each(?1)",
        [&portraits],
    )?;
    let native_resolutions = serde_json::to_string(&native_resolutions)?;
    tx.execute(
        "DELETE FROM native_resolution_builds WHERE build_key NOT IN (SELECT value FROM json_each(?1))",
        [&native_resolutions],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO native_resolution_builds SELECT value FROM json_each(?1)",
        [&native_resolutions],
    )?;
    let game_managed_resolutions = serde_json::to_string(&game_managed_resolutions)?;
    tx.execute(
        "DELETE FROM game_managed_resolution_builds WHERE build_key NOT IN (SELECT value FROM json_each(?1))",
        [&game_managed_resolutions],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO game_managed_resolution_builds SELECT value FROM json_each(?1)",
        [&game_managed_resolutions],
    )?;
    let keys = {
        let mut stmt = tx.prepare("SELECT build_key FROM runtime_manifests")?;
        stmt.query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for key in keys {
        if !data.builds.contains_key(&key) {
            tx.execute("DELETE FROM runtime_manifests WHERE build_key=?1", [key])?;
        }
    }
    let keys = {
        let mut stmt = tx.prepare("SELECT build_key FROM cloud_manifests")?;
        stmt.query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for key in keys {
        if !data.builds.contains_key(&key) {
            tx.execute("DELETE FROM cloud_manifests WHERE build_key=?1", [key])?;
        }
    }
    let keys = {
        let mut stmt = tx.prepare("SELECT build_key FROM intent_manifests")?;
        stmt.query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for key in keys {
        if !data.builds.contains_key(&key) {
            tx.execute("DELETE FROM intent_manifests WHERE build_key=?1", [key])?;
        }
    }
    let keys = {
        let mut stmt = tx.prepare("SELECT build_key FROM sdk_manifests")?;
        stmt.query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for key in keys {
        if !data.builds.contains_key(&key) {
            tx.execute("DELETE FROM sdk_manifests WHERE build_key=?1", [key])?;
        }
    }
    let keys = {
        let mut stmt = tx.prepare("SELECT build_key FROM dedicated_manifests")?;
        stmt.query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for key in keys {
        if !data.builds.contains_key(&key) {
            tx.execute("DELETE FROM dedicated_manifests WHERE build_key=?1", [key])?;
        }
    }
    let appearance_profiles = {
        let mut stmt = tx.prepare("SELECT profile FROM appearance_settings")?;
        stmt.query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for profile in appearance_profiles {
        if !data.members.contains_key(&profile) {
            tx.execute(
                "DELETE FROM appearance_settings WHERE profile=?1",
                [profile],
            )?;
        }
    }
    Ok(serde_json::to_string(&value)?)
}
pub struct Database {
    pub connection: Mutex<Connection>,
    catalog: Mutex<Option<(u64, std::sync::Arc<Data>)>>,
}
impl Database {
    pub fn open(root: &Path) -> Result<Self> {
        identity::check_state(root)?;
        std::fs::create_dir_all(root)?;
        let mut c = Connection::open(root.join("platform.sqlite"))?;
        c.busy_timeout(std::time::Duration::from_secs(5))?;
        c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
          CREATE TABLE IF NOT EXISTS platform (id INTEGER PRIMARY KEY CHECK(id=1), data TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS saves (owner TEXT, app TEXT, slot TEXT, version INTEGER NOT NULL, body TEXT NOT NULL, PRIMARY KEY(owner,app,slot));")?;
        crate::cloud::initialize(&c)?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS native_v1 (id INTEGER PRIMARY KEY CHECK(id=1), data TEXT NOT NULL);
            INSERT OR IGNORE INTO native_v1(id,data) VALUES(1,'{\"pairs\":{},\"devices\":{},\"requests\":{}}');")?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS private_groups(id INTEGER PRIMARY KEY CHECK(id=1), data TEXT NOT NULL);")?;
        c.execute(
            "INSERT OR IGNORE INTO private_groups(id,data) VALUES(1,?1)",
            [serde_json::to_string(&groups::Groups::default())?],
        )?;
        metadata::initialize(&c)?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS deployments(id INTEGER PRIMARY KEY CHECK(id=1), data TEXT NOT NULL); INSERT OR IGNORE INTO deployments VALUES(1,'{}');")?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS visits(id INTEGER PRIMARY KEY CHECK(id=1), data TEXT NOT NULL); INSERT OR IGNORE INTO visits VALUES(1,'{}');")?;
        c.execute(
            "CREATE TABLE IF NOT EXISTS gifts(id INTEGER PRIMARY KEY CHECK(id=1), data TEXT NOT NULL)",
            [],
        )?;
        c.execute(
            "INSERT OR IGNORE INTO gifts(id,data) VALUES(1,?1)",
            [serde_json::to_string(&gifts::Records::default())?],
        )?;
        channels::initialize(&mut c)?;
        screenshots::initialize(&c)?;
        house_calls::initialize(&c)?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS update_reactions(
            deployment TEXT NOT NULL, profile TEXT NOT NULL, publication TEXT NOT NULL, emoji TEXT NOT NULL,
            PRIMARY KEY(deployment,profile)) WITHOUT ROWID;")?;
        releases::initialize(&c)?;
        crate::notifications::initialize(&c)?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS portrait_builds(build_key TEXT PRIMARY KEY);
          CREATE TABLE IF NOT EXISTS native_resolution_builds(build_key TEXT PRIMARY KEY);
          CREATE TABLE IF NOT EXISTS game_managed_resolution_builds(build_key TEXT PRIMARY KEY);
          CREATE TABLE IF NOT EXISTS sdk_manifests(build_key TEXT PRIMARY KEY, declaration TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS game_urls(app TEXT PRIMARY KEY, declaration TEXT NOT NULL);")?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS server_builds(build_key TEXT PRIMARY KEY, declaration TEXT NOT NULL);")?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS intent_manifests(build_key TEXT PRIMARY KEY, declaration TEXT NOT NULL);")?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS runtime_manifests(build_key TEXT PRIMARY KEY, server_start TEXT NOT NULL);")?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS dedicated_manifests(build_key TEXT PRIMARY KEY, declaration TEXT NOT NULL);")?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS voice_settings(profile TEXT PRIMARY KEY, revision INTEGER NOT NULL DEFAULT 1, data TEXT NOT NULL);")?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS appearance_settings(profile TEXT PRIMARY KEY, data TEXT NOT NULL);")?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS starred_games(profile TEXT NOT NULL, app TEXT NOT NULL, starred_at INTEGER NOT NULL, PRIMARY KEY(profile, app)) WITHOUT ROWID;")?;
        // Hash, app id, and consumed time only. A later catalog rewrite cannot
        // turn a used code back into a live claim, and the token is never stored.
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS setup_claim_tombstones(
                token_hash TEXT PRIMARY KEY,
                app TEXT NOT NULL,
                consumed INTEGER NOT NULL
            );",
        )?;
        c.execute(
            "INSERT OR IGNORE INTO platform(id,data) VALUES(1,?1)",
            [serde_json::to_string(&Data::default())?],
        )?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS sdk_targets(build_key TEXT PRIMARY KEY,declaration TEXT NOT NULL);")?;
        activity::initialize(&mut c)?;
        progress::initialize(&c)?;
        storage_lifecycle::initialize(&mut c)?;
        member_link::initialize(&c)?;
        let db = Self {
            catalog: Mutex::new(None),
            connection: Mutex::new(c),
        };
        db.edit_transaction(|d, tx| {
            let games: Vec<_> = d
                .apps
                .iter()
                .map(|(app, a)| {
                    (
                        app.clone(),
                        d.builds[&format!("{app}/{}", a.build)]
                            .manifest
                            .title
                            .clone(),
                    )
                })
                .collect();
            for (app, title) in games {
                crate::game_urls::assign(d, &app, &title);
            }
            // An existing installation proves only the current live release.
            // Earlier ready builds might have been private or merely queued.
            for (app, active) in &d.apps {
                if !matches!(d.beta_kind(app), BetaKind::New) {
                    storage_lifecycle::record_live(tx, &format!("{app}/{}", active.build))?;
                }
            }
            purge_orphaned_beta_saves(tx, &d.betas)?;
            Ok(())
        })?;
        Ok(db)
    }
    pub fn catalog(&self) -> Result<std::sync::Arc<Data>> {
        let mut c = self.connection.lock().unwrap();
        let tx = c.transaction()?;
        self.cached_catalog(&tx)
    }
    pub fn read(&self) -> Result<Data> {
        let mut c = self.connection.lock().unwrap();
        let tx = c.transaction()?;
        let mut data = (*self.cached_catalog(&tx)?).clone();
        activity::load(&tx, &mut data)?;
        tx.commit()?;
        Ok(data)
    }
    pub(crate) fn cached_catalog(&self, tx: &Transaction<'_>) -> Result<std::sync::Arc<Data>> {
        let revision: u64 = tx.query_row(
            "SELECT revision FROM catalog_revision WHERE id=1",
            [],
            |r| r.get(0),
        )?;
        let mut cached = self.catalog.lock().unwrap();
        if cached.as_ref().is_none_or(|(v, _)| *v != revision) {
            let raw: String =
                tx.query_row("SELECT data FROM platform_catalog WHERE id=1", [], |r| {
                    r.get(0)
                })?;
            let decoded = std::sync::Arc::new(decode_catalog(tx, &raw)?);
            if cached.as_ref().is_none_or(|(v, _)| *v < revision) {
                *cached = Some((revision, decoded.clone()));
            }
            return Ok(decoded);
        }
        Ok(cached.as_ref().unwrap().1.clone())
    }
    pub fn edit<T>(&self, f: impl FnOnce(&mut Data) -> Result<T>) -> Result<T> {
        self.edit_transaction(|data, _| f(data))
    }
    /// Same write-path pruning as expired `setup_claims`: drop aged rows without
    /// rewriting the catalog. Lookup also ignores anything past the window.
    pub(crate) fn prune_setup_tombstones(&self, time: u64) -> Result<()> {
        self.connection.lock().unwrap().execute(
            "DELETE FROM setup_claim_tombstones WHERE consumed<=?1",
            params![time.saturating_sub(SETUP_TOMBSTONE_SECONDS)],
        )?;
        Ok(())
    }
    pub(crate) fn edit_transaction<T>(
        &self,
        f: impl FnOnce(&mut Data, &Transaction<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut c = self.connection.lock().unwrap();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut data = (*self.cached_catalog(&tx)?).clone();
        activity::load(&tx, &mut data)?;
        let result = f(&mut data, &tx)?;
        // A writer permit is visible only within this immediate transaction.
        tx.execute("INSERT INTO sdk_writer VALUES(1)", [])?;
        data.sdk_art_bytes = progress::art_bytes(&tx)?;
        tx.execute(
            "UPDATE platform SET data=?1 WHERE id=1",
            [encode_catalog(&tx, &mut data)?],
        )?;
        tx.execute("DELETE FROM sdk_writer", [])?;
        let revision: u64 = tx.query_row(
            "SELECT revision FROM catalog_revision WHERE id=1",
            [],
            |r| r.get(0),
        )?;
        data.launches.clear();
        data.presence.clear();
        let mut cached = self.catalog.lock().unwrap();
        tx.commit()?;
        *cached = Some((revision, std::sync::Arc::new(data)));
        Ok(result)
    }
    pub fn voice_settings_load(&self, profile: &str) -> Result<(u64, crate::voice::AudioSettings)> {
        let c = self.connection.lock().unwrap();
        let row = c.query_row(
            "SELECT revision, data FROM voice_settings WHERE profile=?1",
            [profile],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        );
        match row {
            Ok((rev, raw)) => {
                let mut settings: crate::voice::AudioSettings =
                    serde_json::from_str(&raw).context("decode saved voice settings")?;
                settings.normalize();
                Ok((rev.max(1) as u64, settings))
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                Ok((1, crate::voice::AudioSettings::default()))
            }
            Err(error) => Err(error.into()),
        }
    }
    pub fn voice_settings_patch(
        &self,
        profile: &str,
        patch: &crate::voice::AudioSettingsPatch,
        allow_processing: bool,
    ) -> Result<(u64, crate::voice::AudioSettings, bool)> {
        let mut c = self.connection.lock().unwrap();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (existing_rev, mut settings) = match tx.query_row(
            "SELECT revision, data FROM voice_settings WHERE profile=?1",
            [profile],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        ) {
            Ok((rev, raw)) => {
                let mut parsed: crate::voice::AudioSettings =
                    serde_json::from_str(&raw).context("decode saved voice settings")?;
                parsed.normalize();
                (rev.max(1) as u64, parsed)
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                (1, crate::voice::AudioSettings::default())
            }
            Err(error) => return Err(error.into()),
        };
        let changed = settings.apply_patch(patch, allow_processing)?;
        let rev = if changed {
            settings.normalize();
            let encoded = serde_json::to_string(&settings)?;
            let next: i64 = tx.query_row(
                "INSERT INTO voice_settings(profile, revision, data) VALUES(?1, 2, ?2)
                 ON CONFLICT(profile) DO UPDATE SET revision = revision + 1, data = excluded.data
                 RETURNING revision",
                rusqlite::params![profile, encoded],
                |r| r.get(0),
            )?;
            next.max(1) as u64
        } else {
            existing_rev
        };
        tx.commit()?;
        Ok((rev, settings, changed))
    }
    pub fn appearance_load(
        &self,
        profile: &str,
    ) -> Result<Option<crate::portal::themes::Appearance>> {
        let c = self.connection.lock().unwrap();
        let row = c.query_row(
            "SELECT data FROM appearance_settings WHERE profile=?1",
            [profile],
            |r| r.get::<_, String>(0),
        );
        match row {
            Ok(raw) => {
                let parsed: crate::portal::themes::Appearance =
                    serde_json::from_str(&raw).context("decode saved appearance settings")?;
                Ok(Some(parsed))
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
    pub fn appearance_save(
        &self,
        profile: &str,
        appearance: &crate::portal::themes::Appearance,
    ) -> Result<bool> {
        let c = self.connection.lock().unwrap();
        let encoded = serde_json::to_string(appearance)?;
        let changed = c.execute(
            "INSERT INTO appearance_settings(profile, data) VALUES(?1, ?2)
             ON CONFLICT(profile) DO UPDATE SET data = excluded.data WHERE appearance_settings.data != excluded.data",
            params![profile, encoded],
        )?;
        Ok(changed != 0)
    }
    pub fn record_build_file(&self, key: &str, path: String, size: u64) -> Result<()> {
        let mut c = self.connection.lock().unwrap();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut data = (*self.cached_catalog(&tx)?).clone();
        let build = data
            .builds
            .get_mut(key)
            .ok_or_else(|| crate::portal::fault(404, "create the build first"))?;
        std::sync::Arc::make_mut(&mut build.files).insert(path, size);
        let files = serde_json::to_string(&*build.files)?;
        tx.execute(
            "UPDATE platform_catalog SET data=json_set(data,?1,json(?2)) WHERE id=1",
            params![format!("$.builds.\"{key}\".files"), files],
        )?;
        storage_lifecycle::touch(&tx, key, now())?;
        let revision: u64 = tx.query_row(
            "SELECT revision FROM catalog_revision WHERE id=1",
            [],
            |r| r.get(0),
        )?;
        let mut cached = self.catalog.lock().unwrap();
        tx.commit()?;
        *cached = Some((revision, std::sync::Arc::new(data)));
        Ok(())
    }
    pub fn record_server_build_file(
        &self,
        key: &str,
        path: String,
        size: u64,
        sha256: &str,
    ) -> Result<()> {
        let mut c = self.connection.lock().unwrap();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut data = (*self.cached_catalog(&tx)?).clone();
        let job = data
            .server_builds
            .get_mut(key)
            .ok_or_else(|| crate::portal::fault(404, "create a build with server_recipe first"))?;
        if let Some(seal) = job.seal.as_mut() {
            seal.sha256.insert(path.clone(), sha256.into());
        }
        job.files.insert(path, size);
        let declaration = serde_json::to_string(job)?;
        tx.execute(
            "UPDATE server_builds SET declaration=?2 WHERE build_key=?1",
            params![key, declaration],
        )?;
        storage_lifecycle::touch(&tx, key, now())?;
        let revision: u64 = tx.query_row(
            "SELECT revision FROM catalog_revision WHERE id=1",
            [],
            |r| r.get(0),
        )?;
        let mut cached = self.catalog.lock().unwrap();
        tx.commit()?;
        *cached = Some((revision, std::sync::Arc::new(data)));
        Ok(())
    }
    pub fn native_devices(&self, email: &str) -> Result<serde_json::Value> {
        let c = self.connection.lock().unwrap();
        let raw: String = c.query_row("SELECT data FROM native_v1 WHERE id=1", [], |r| r.get(0))?;
        let native: crate::native::Data = serde_json::from_str(&raw)?;
        Ok(serde_json::json!({
            "devices": native
                .devices
                .iter()
                .filter(|(_, x)| x.email == email)
                .map(|(id, x)| serde_json::json!({"id": id, "created": x.created}))
                .collect::<Vec<_>>()
        }))
    }
    pub fn native_edit<T>(
        &self,
        f: impl FnOnce(&mut Data, &mut crate::native::Data) -> Result<T>,
    ) -> Result<T> {
        let mut c = self.connection.lock().unwrap();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut data = (*self.cached_catalog(&tx)?).clone();
        activity::load(&tx, &mut data)?;
        let before_launches = data.launches.clone();
        let raw: String =
            tx.query_row("SELECT data FROM native_v1 WHERE id=1", [], |r| r.get(0))?;
        let mut native: crate::native::Data = serde_json::from_str(&raw)?;
        native.pairs.retain(|_, p| p.expires > now());
        native.requests.retain(|_, p| p.expires > now());
        let result = f(&mut data, &mut native)?;
        native.launch_devices.retain(|id, device| {
            let Some(launch) = data.launches.get_mut(id) else {
                return false;
            };
            if !native.devices.contains_key(device) {
                launch.end(now(), LaunchEnd::DeviceUnpaired);
                return false;
            }
            !launch.ended
        });
        for (id, launch) in &data.launches {
            if before_launches.get(id).is_none_or(|old| {
                serde_json::to_value(old).ok() != serde_json::to_value(launch).ok()
            }) {
                tx.execute(
                    "INSERT INTO runtime_launches(id,data) VALUES(?1,?2)
                     ON CONFLICT(id) DO UPDATE SET data=excluded.data WHERE data!=excluded.data",
                    params![id, serde_json::to_string(launch)?],
                )?;
            }
        }
        let encoded = serde_json::to_string(&native)?;
        if encoded != raw {
            tx.execute("UPDATE native_v1 SET data=?1 WHERE id=1", [encoded])?;
        }
        tx.commit()?;
        Ok(result)
    }
    pub fn save_read(
        &self,
        owner: &str,
        app: &str,
        slot: &str,
    ) -> Result<(u64, serde_json::Value)> {
        let row: Option<(u64, String)> = self
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT version,body FROM saves WHERE owner=?1 AND app=?2 AND slot=?3",
                params![owner, app, slot],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match row {
            Some((v, b)) => Ok((v, serde_json::from_str(&b)?)),
            None => Ok((0, serde_json::Value::Null)),
        }
    }
    pub fn save_write(
        &self,
        owner: &str,
        app: &str,
        slot: &str,
        expected: u64,
        body: &serde_json::Value,
    ) -> Result<u64> {
        let body = serde_json::to_string(body)?;
        ensure!(
            body.len() <= 1024 * 1024,
            crate::portal::fault(413, "save limit is 1 MiB per slot")
        );
        let mut c = self.connection.lock().unwrap();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: u64 = tx
            .query_row(
                "SELECT version FROM saves WHERE owner=?1 AND app=?2 AND slot=?3",
                params![owner, app, slot],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        ensure!(
            version == expected,
            crate::portal::fault(409, "save changed on another device; reload before saving")
        );
        let count: u64 = tx.query_row(
            "SELECT count(*) FROM saves WHERE owner=?1 AND app=?2",
            params![owner, app],
            |r| r.get(0),
        )?;
        ensure!(
            version > 0 || count < 16,
            crate::portal::fault(413, "limit of 16 save slots per game")
        );
        tx.execute("INSERT INTO saves(owner,app,slot,version,body) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(owner,app,slot) DO UPDATE SET version=excluded.version,body=excluded.body",params![owner,app,slot,version+1,body])?;
        tx.commit()?;
        Ok(version + 1)
    }
    pub fn starred_apps(&self, profile: &str) -> Result<std::collections::BTreeSet<String>> {
        let c = self.connection.lock().unwrap();
        let mut statement = c.prepare("SELECT app FROM starred_games WHERE profile=?1")?;
        let rows = statement
            .query_map([profile], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<std::collections::BTreeSet<_>>>()?;
        Ok(rows)
    }
    pub fn set_starred(&self, profile: &str, app: &str, starred: bool) -> Result<()> {
        let mut c = self.connection.lock().unwrap();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if starred {
            tx.execute(
                "INSERT INTO starred_games(profile, app, starred_at) VALUES(?1, ?2, ?3)
                 ON CONFLICT(profile, app) DO NOTHING",
                params![profile, app, now()],
            )?;
        } else {
            tx.execute(
                "DELETE FROM starred_games WHERE profile=?1 AND app=?2",
                params![profile, app],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn cleanup(&self) -> Result<Vec<(String, Launch)>> {
        self.cleanup_at(now())
    }

    pub fn cleanup_at(&self, time: u64) -> Result<Vec<(String, Launch)>> {
        let mut c = self.connection.lock().unwrap();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let expired = {
            let mut stmt=tx.prepare("DELETE FROM runtime_launches WHERE json_extract(data,'$.expires')<=?1 AND
                (NOT json_extract(data,'$.exchanged') OR COALESCE(json_extract(data,'$.ended'),0) OR json_extract(data,'$.seen')+?2<=?1) RETURNING id,data")?;
            let rows = stmt.query_map([time, STALE], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            let mut expired = Vec::new();
            for row in rows {
                let (id, raw) = row?;
                let l: Launch = serde_json::from_str(&raw)?;
                if l.seen != 0 {
                    expired.push((id, l));
                }
            }
            expired
        };
        tx.execute("DELETE FROM runtime_presence WHERE seen+300<=?1", [time])?;
        let mut data = Data::default();
        activity::load(&tx, &mut data)?;
        let active: std::collections::BTreeSet<_> = data
            .launches
            .iter()
            .filter(|(_, l)| l.guest)
            .map(|(id, _)| format!("guest-{id}"))
            .collect();
        // Also catch guest rows orphaned by an older binary or interrupted cleanup.
        let owners = {
            let mut statement = tx.prepare("SELECT owner FROM saves WHERE owner LIKE 'guest-%' UNION SELECT owner FROM cloud_revisions WHERE owner LIKE 'guest-%' UNION SELECT owner FROM cloud_receipts WHERE owner LIKE 'guest-%'")?;
            statement
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for owner in owners.into_iter().filter(|owner| !active.contains(owner)) {
            tx.execute("DELETE FROM saves WHERE owner=?1", [&owner])?;
            crate::cloud::delete_owner(&tx, &owner)?;
        }
        member_link::expire(&tx, time)?;
        tx.commit()?;
        Ok(expired)
    }
}
pub fn member(config: &Config, email: &str, name: &str, admin: bool, enabled: bool) -> Result<()> {
    let email = email.trim().to_lowercase();
    ensure!(
        email.contains('@') && email.len() < 254 && !email.chars().any(char::is_whitespace),
        "invalid email"
    );
    ensure!(
        !name.trim().is_empty() && name.chars().count() <= 40,
        "name must contain 1–40 characters"
    );
    Database::open(&config.controller.state_dir)?.edit(|d| {
        let email = d.invitation_key(&email)?;
        d.set_member(&email, name, admin, enabled);
        Ok(())
    })
}
/// Newest credentials first. A missing time sorts after every timestamp.
pub(crate) fn admin_credential_rank(created: Option<u64>) -> (bool, u64) {
    match created {
        Some(time) => (false, u64::MAX - time),
        None => (true, 0),
    }
}

pub fn credential(data: &mut Data, app: &str, role: &str, label: &str) -> Result<(String, String)> {
    ensure!(crate::config::slug(app), "invalid app id");
    ensure!(
        role == "publish"
            || role == "server"
            || (role == "metadata" && app == "all-games")
            || (role == "metadata-group" && data.groups.names.contains_key(app)),
        "invalid credential role"
    );
    let id = secret()[..16].to_string();
    let token = secret();
    data.credentials.insert(
        id.clone(),
        Credential {
            app: app.into(),
            role: role.into(),
            label: label.into(),
            hash: hash(&token),
            owner: None,
            created: Some(now()),
        },
    );
    Ok((id, token))
}

/// Remove one credential by its exact stored id.
///
/// This is the removal the admin revoke endpoint performs. A missing id removes
/// nothing. Callers persist the change with [`Database::edit`]: that write bumps
/// the catalog revision, so a running server drops its cached catalog on the
/// next request and the pass stops working without a restart.
pub fn revoke_credential(data: &mut Data, id: &str) -> Option<Credential> {
    data.credentials.remove(id)
}

/// Public fields safe to print after revoking a publisher pass. No token or hash.
pub struct RevokedPublisherPass {
    pub id: String,
    pub label: String,
    pub app: String,
}

/// Revoke the publisher pass with this exact id, using [`revoke_credential`].
///
/// Unknown ids and credentials that are not publisher passes are left unchanged.
/// The match is the stored id only: no prefix, substring, or token lookup.
pub fn revoke_publisher_pass(db: &Database, id: &str) -> Result<RevokedPublisherPass> {
    ensure!(!id.is_empty(), "publisher pass id required");
    db.edit(|data| {
        let credential = data
            .credentials
            .get(id)
            .context("publisher pass was not found; copy the id field, not the token")?;
        ensure!(
            credential.role == "publish",
            "'{id}' is not a publisher pass"
        );
        let removed = revoke_credential(data, id)
            .context("publisher pass was not found; copy the id field, not the token")?;
        Ok(RevokedPublisherPass {
            id: id.to_owned(),
            label: removed.label,
            app: removed.app,
        })
    })
}

/// Local operator-only dogfood entry point. Produces a single-use guest launch,
/// scoped to one hidden preview, without handing automation a Google session.
pub fn preview(
    config: &Config,
    app: &str,
    email: &str,
    intent: Option<crate::launch_intent::Intent>,
) -> Result<serde_json::Value> {
    let email = email.to_lowercase();
    Database::open(&config.controller.state_dir)?.edit(|d| {
        let email = d.member_key(&email)?;
        ensure!(d.profile_enabled(&email)&&d.members[&email].admin,"preview requires an existing enabled admin");
        d.require_app_group(&email, app)?;
        let selected=d.apps.get(app).context("unknown app")?;
        ensure!(!selected.listed,"operator preview only accepts hidden test games");
        ensure!(d.held_build(app)!=Some(selected.build.as_str()),"operator preview does not open an unpublished beta");
        let build=d.builds.get(&format!("{app}/{}",selected.build)).context("missing build")?;
        if let Some(sdk) = &build.manifest.sdk { sdk.admit(&crate::sdk_contract::with_peerjs(config.controller.turn.is_some(), config.controller.peerjs_port.is_some()))?; }
        ensure!(build.server.is_none() || build.manifest.server_start.is_some(),"operator preview requires a client-only or on-demand web game");
        if let Some(intent) = &intent { intent.validate(&build.manifest)?; }
        let id=secret()[..32].to_string();let token=secret();
        let host=crate::game_urls::host(d, app, &id, &config.controller.domain);
        d.launches.insert(id.clone(),Launch { guest_number: None, deployment: None, visit: None,intent,app:app.into(),build:selected.build.clone(),email,guest:true,host:host.clone(),token_hash:hash(&token),exchanged:false,expires:now()+300,ended:false, end_reason: None, library_session: String::new(),grant_expires:now()+120,seen:now(),lease_id:None,lease_token:None,beta:false});
        Ok(serde_json::json!({"launch_id":id,"url":format!("https://{host}/_infuser/launch#infuser={token}")}))
    })
}

#[cfg(test)]
mod side_table_tests {
    use super::*;

    #[test]
    fn a_missing_side_table_reads_as_empty() {
        let connection = Connection::open_in_memory().unwrap();
        assert_eq!(side_document(&connection, "gifts", "{}").unwrap(), "{}");
        assert_eq!(side_document(&connection, "visits", "{}").unwrap(), "{}");
        connection
            .execute_batch(
                "CREATE TABLE gifts(id INTEGER PRIMARY KEY, data TEXT NOT NULL);
                 INSERT INTO gifts VALUES(1,'{\"gifts\":{},\"state\":{}}');",
            )
            .unwrap();
        let records: gifts::Records =
            serde_json::from_str(&side_document(&connection, "gifts", "{}").unwrap()).unwrap();
        assert!(records.gifts.is_empty());
    }

    #[test]
    fn credentials_without_created_default_and_sort_newest_first() {
        let legacy = r#"{"app":"pond","role":"publish","label":"Pond","hash":"abc"}"#;
        let credential: Credential = serde_json::from_str(legacy).unwrap();
        assert_eq!(credential.created, None);
        let stored = serde_json::to_string(&credential).unwrap();
        assert_eq!(
            serde_json::from_str::<Credential>(&stored).unwrap().created,
            None
        );
        let stamped =
            r#"{"app":"pond","role":"publish","label":"Pond","hash":"abc","created":1700000000}"#;
        assert_eq!(
            serde_json::from_str::<Credential>(stamped).unwrap().created,
            Some(1_700_000_000)
        );

        let mut rows = [
            ("old", Some(10_u64)),
            ("missing-a", None),
            ("new", Some(30)),
            ("missing-b", None),
            ("mid", Some(20)),
            ("same", Some(30)),
        ];
        rows.sort_by_key(|(_, created)| admin_credential_rank(*created));
        assert_eq!(
            rows.map(|(label, _)| label),
            ["new", "same", "mid", "old", "missing-a", "missing-b"]
        );
    }
}
