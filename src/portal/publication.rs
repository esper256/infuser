//! Bounded publisher work, with artifact IO outside the gameplay coordination lock.
use super::*;
use crate::publish_limits as limits;
use anyhow::Context;
use axum::{
    extract::{FromRequestParts, MatchedPath},
    middleware::Next,
};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::sync::{OwnedMutexGuard, OwnedSemaphorePermit};

pub(super) struct Mutation {
    _maintenance: Option<Arc<crate::maintenance::Work>>,
    _slot: OwnedSemaphorePermit,
    _app: OwnedMutexGuard<()>,
}
#[derive(Clone)]
pub(super) struct Staged {
    pub file: Arc<tempfile::NamedTempFile>,
    pub bytes: u64,
    pub sha256: String,
}
impl Platform {
    pub(super) fn app_lock(&self, app: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.app_mutations.lock().unwrap();
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(app).and_then(std::sync::Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(app.to_owned(), Arc::downgrade(&lock));
        lock
    }
}
// This middleware wraps capture and body extraction, sharing one installation-wide
// admission semaphore across every publisher route. Busy requests never buffer bodies.
pub(super) async fn admit(State(p): State<Platform>, request: Request, next: Next) -> Response {
    if !matches!(
        request.method().as_str(),
        "POST" | "PUT" | "PATCH" | "DELETE"
    ) {
        return next.run(request).await;
    }
    let (mut parts, body) = request.into_parts();
    let Ok(Path(mut values)) =
        Path::<BTreeMap<String, String>>::from_request_parts(&mut parts, &p).await
    else {
        return next.run(Request::from_parts(parts, body)).await;
    };
    let Some(app) = values.remove("app") else {
        return next.run(Request::from_parts(parts, body)).await;
    };
    let route = parts
        .extensions
        .get::<MatchedPath>()
        .map(|p| p.as_str())
        .unwrap_or("")
        .to_owned();
    let authorization = if route.starts_with("/api/metadata/")
        || route.ends_with("/metadata")
        || route.ends_with("/card-art")
    {
        metadata::authorize(&p, &parts.headers, &app)
    } else {
        p.publisher(&parts.headers, Some(&app), "publish")
            .map(|_| ())
    };
    if let Err(error) = authorization {
        return Error(error).into_response();
    }
    // Reject a bad or over-cap length before the slot and the app lock, so a
    // header cannot hold either while the body is refused.
    let upload = if route.ends_with("/files/{*path}") {
        let limit = if route.contains("/server/files/") {
            p.server_file_limit(&app, &values)
        } else {
            limits::FILE_BYTES
        };
        match content_length_header(&parts.headers)
            .and_then(|declared| capped_content_length(declared, limit))
        {
            Ok(declared) => Some((limit, declared)),
            Err(error) => return Error(error).into_response(),
        }
    } else {
        None
    };
    let Ok(slot) = p.publication_slots.clone().try_acquire_owned() else {
        let mut response = Error(fault(
            503,
            "Publishing is busy; retry this request shortly.",
        ))
        .into_response();
        response
            .headers_mut()
            .insert("retry-after", "1".parse().unwrap());
        return response;
    };
    if parts.method.as_str() == "PUT"
        && route.ends_with("/builds/{build}")
        && let Some(build) = values.get("build").filter(|build| slug(build))
        && slug(&app)
    {
        let platform = p.clone();
        let key = build_key(&app, build);
        let source_app = app.clone();
        // Reclaim only expired, unprotected objects before this request takes
        // the app lock. The incoming build is excluded even if a publisher is
        // resuming it. Cap retirement waits until create_build accepts the
        // request, so a rejected create does not drop a build.
        match tokio::task::spawn_blocking(move || {
            platform.reclaim_under_pressure(&source_app, &key)
        })
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => p.warn_storage_cleanup(&error),
            Err(error) => tracing::warn!(%error, "pre-upload storage worker failed"),
        }
    }
    let lock = p.app_lock(&app);
    let guard =
        match tokio::time::timeout(std::time::Duration::from_secs(5), lock.lock_owned()).await {
            Ok(lock) => Arc::new(Mutation {
                _maintenance: parts
                    .extensions
                    .get::<Arc<crate::maintenance::Work>>()
                    .cloned(),
                _slot: slot,
                _app: lock,
            }),
            Err(_) => {
                let mut response = Error(fault(
                    503,
                    "Another update for this game is still running; retry shortly.",
                ))
                .into_response();
                response
                    .headers_mut()
                    .insert("retry-after", "1".parse().unwrap());
                return response;
            }
        };
    parts.extensions.insert(guard.clone());
    if let Some((limit, declared)) = upload {
        if route.contains("/server/files/") && p.server_file_limit(&app, &values) != limit {
            return Error(fault(409, "server recipe changed; retry the upload")).into_response();
        }
        let input = body
            .into_data_stream()
            .map(|chunk| chunk.map_err(|_| fault(400, "Upload was interrupted; retry the file.")));
        match stage(&p, input, limit, declared).await {
            Ok(staged) => {
                parts.extensions.insert(staged);
                next.run(Request::from_parts(parts, Body::empty())).await
            }
            Err(error) => Error(error).into_response(),
        }
    } else {
        next.run(Request::from_parts(parts, body)).await
    }
}
// Account only bytes not yet materialized in the staging filesystem. The
// reservation is released on cancellation, upload failure, or successful sync.
struct UploadReservation {
    total: Arc<Mutex<u64>>,
    remaining: u64,
}
impl UploadReservation {
    fn acquire(p: &Platform, root: &std::path::Path, limit: u64, enabled: bool) -> Result<Self> {
        Self::acquire_with_available(
            p.staging_reservations.clone(),
            p.reserve_bytes(),
            limit,
            enabled,
            || {
                let disk = rustix::fs::statvfs(root)?;
                Ok(disk.f_bavail.saturating_mul(disk.f_frsize))
            },
        )
    }
    // Evaluate the filesystem observation under the same reservation lock.
    fn acquire_with_available(
        total: Arc<Mutex<u64>>,
        reserve: u64,
        limit: u64,
        enabled: bool,
        available: impl FnOnce() -> Result<u64>,
    ) -> Result<Self> {
        {
            let mut reserved = total.lock().unwrap();
            let required = if enabled {
                reserved.saturating_add(limit)
            } else {
                limits::ADMISSION_SLOTS as u64 * limits::FILE_BYTES
            };
            anyhow::ensure!(
                available()? >= reserve.saturating_add(required),
                fault(
                    507,
                    "host disk reserve cannot accommodate this upload and outstanding uploads"
                )
            );
            *reserved = (*reserved).saturating_add(limit);
        }
        Ok(Self {
            total,
            remaining: limit,
        })
    }
    fn check(&self, p: &Platform, root: &std::path::Path) -> Result<()> {
        let reserved = self.total.lock().unwrap();
        let disk = rustix::fs::statvfs(root)?;
        anyhow::ensure!(
            disk.f_bavail.saturating_mul(disk.f_frsize)
                >= p.reserve_bytes().saturating_add(*reserved),
            fault(
                507,
                "host disk reserve changed during the upload; retry after space is available"
            )
        );
        Ok(())
    }
    fn written(&mut self, bytes: u64) {
        let written = bytes.min(self.remaining);
        self.remaining -= written;
        let mut reserved = self.total.lock().unwrap();
        *reserved -= written;
    }
}
impl Drop for UploadReservation {
    fn drop(&mut self) {
        let mut total = self.total.lock().unwrap();
        *total -= self.remaining;
    }
}
impl Platform {
    fn reserve_bytes(&self) -> u64 {
        self.config()
            .controller
            .disk_reserve_mb
            .saturating_mul(limits::MIB)
    }
    pub(super) fn storage_enabled(&self) -> bool {
        platform::storage_lifecycle::enabled(&self.config().controller.state_dir)
    }
    pub(super) fn ensure_publish_disk(&self, legacy_extra: u64) -> Result<()> {
        self.ensure_publish_disk_for(if self.storage_enabled() {
            0
        } else {
            legacy_extra
        })
    }
    pub(super) fn ensure_publish_disk_for(&self, additional: u64) -> Result<()> {
        let reserved = self.staging_reservations.lock().unwrap();
        let disk = rustix::fs::statvfs(&self.config().controller.state_dir)?;
        let outstanding = if self.storage_enabled() { *reserved } else { 0 };
        anyhow::ensure!(
            disk.f_bavail.saturating_mul(disk.f_frsize)
                >= self
                    .reserve_bytes()
                    .saturating_add(outstanding)
                    .saturating_add(additional),
            fault(
                507,
                "host disk reserve is needed for outstanding uploads; retry after space is available"
            )
        );
        Ok(())
    }
    fn reclaim_under_pressure(&self, app: &str, excluded: &str) -> Result<()> {
        if !self.storage_enabled() {
            return Ok(());
        }
        let data = self.db.catalog()?;
        let used = server_builds::content_bytes(&data);
        let budget = self
            .config()
            .controller
            .content_budget_mb
            .saturating_mul(limits::MIB);
        let disk = rustix::fs::statvfs(&self.config().controller.state_dir)?;
        let free = disk.f_bavail.saturating_mul(disk.f_frsize);
        let count = data
            .builds
            .keys()
            .filter(|k| k.starts_with(&format!("{app}/")))
            .count();
        if used.saturating_add(limits::FILE_BYTES) < budget.saturating_mul(9) / 10
            && free
                >= self
                    .reserve_bytes()
                    .saturating_add(limits::ADMISSION_SLOTS as u64 * limits::FILE_BYTES)
            && count < 12
        {
            return Ok(());
        }
        let time = now();
        if !claim_interval(&self.storage_pressure_at, time, 10) {
            return Ok(());
        }
        // All age-eligible objects are reclaimed; falling below a pressure
        // threshold never extends their retention.
        self.cleanup_storage_excluding(time, Some(excluded))?;
        Ok(())
    }
    /// One oldest removable build for this app. The caller already holds the
    /// app mutation lock, so a second non-blocking lock would fail and skip
    /// the retirement. Storage lock, then the publishing lock inside
    /// `retire_build`. Do not call this while holding the publishing lock.
    fn retire_capped_build(&self, app: &str, excluded: &str) -> Result<()> {
        let prefix = format!("{app}/");
        let count = self
            .db
            .catalog()?
            .builds
            .keys()
            .filter(|key| key.starts_with(&prefix))
            .count();
        if count < 12 {
            return Ok(());
        }
        let state = &self.config().controller.state_dir;
        match std::fs::symlink_metadata(crate::probation::marker_path(state)) {
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let Some(_storage_lock) = crate::rollback::storage_lock(state, false)? else {
            return Ok(());
        };
        let time = now();
        let candidates = self.db.edit_transaction(|d, tx| {
            platform::storage_lifecycle::admission_candidates(tx, d, app, time)
        })?;
        for key in candidates {
            if key == excluded {
                continue;
            }
            let Some((owner, build)) = key.split_once('/') else {
                continue;
            };
            if !slug(owner) || !slug(build) {
                continue;
            }
            if self.retire_build(owner, build, time, BuildRemoval::Cap)? {
                // Report mode still deletes unpinned files for this one build.
                // Snapshot pins keep their bytes, as in automatic cleanup.
                self.finish_retired_files(&key, false)?;
                break;
            }
        }
        Ok(())
    }
}
fn claim_interval(clock: &std::sync::atomic::AtomicU64, time: u64, interval: u64) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let last = clock.load(Relaxed);
    time.saturating_sub(last) >= interval
        && clock.compare_exchange(last, time, Relaxed, Relaxed).is_ok()
}

impl Platform {
    pub fn warn_storage_cleanup(&self, error: &anyhow::Error) {
        if claim_interval(&self.storage_warning_at, now(), 15 * 60) {
            tracing::warn!(%error, "storage lifecycle cleanup paused; will retry");
        }
    }
}

fn upload_io_error(error: std::io::Error) -> anyhow::Error {
    if error.raw_os_error() == Some(rustix::io::Errno::NOSPC.raw_os_error()) {
        fault(
            507,
            "staging filesystem ran out of space; retry after space is available",
        )
    } else {
        error.into()
    }
}

fn content_length_header(headers: &HeaderMap) -> Result<Option<u64>> {
    let Some(value) = headers.get(header::CONTENT_LENGTH) else {
        return Ok(None);
    };
    let text = value
        .to_str()
        .map_err(|_| fault(400, "Content-Length must be a byte count."))?;
    let length = text
        .trim()
        .parse::<u64>()
        .map_err(|_| fault(400, "Content-Length must be a byte count."))?;
    Ok(Some(length))
}

/// Content-Length above the route limit cannot buy a longer deadline.
fn capped_content_length(declared: Option<u64>, limit: u64) -> Result<Option<u64>> {
    let Some(declared) = declared else {
        return Ok(None);
    };
    anyhow::ensure!(
        declared <= limit,
        fault(413, "file exceeds the upload limit")
    );
    Ok(Some(declared.min(limit)))
}

/// How long to wait for the next chunk, or fail when the transfer is already over.
///
/// One rule for a declared length and a chunked body. Silence of 240 seconds
/// fails. After that floor, so does a pace slower than the budget for the bytes
/// received so far. `cap_bytes` is `min(Content-Length, the route limit)`, or
/// the route limit when the length is absent, and caps the whole transfer.
fn next_upload_wait(
    elapsed: std::time::Duration,
    since_byte: std::time::Duration,
    bytes_received: u64,
    cap_bytes: u64,
) -> Result<std::time::Duration, ()> {
    let idle = std::time::Duration::from_secs(limits::UPLOAD_IDLE_SECONDS);
    if since_byte >= idle {
        return Err(());
    }
    let floor = std::time::Duration::from_secs(limits::REQUEST_SECONDS);
    let pace = std::time::Duration::from_secs(limits::upload_budget_seconds(bytes_received));
    if elapsed > floor && elapsed > pace {
        return Err(());
    }
    let cap = std::time::Duration::from_secs(limits::upload_budget_seconds(cap_bytes));
    if elapsed >= cap {
        return Err(());
    }
    let until_pace = pace.saturating_sub(elapsed) + std::time::Duration::from_millis(1);
    let until_cap = cap - elapsed;
    Ok(idle
        .saturating_sub(since_byte)
        .min(until_pace)
        .min(until_cap)
        .max(std::time::Duration::from_millis(1)))
}

async fn stage(
    p: &Platform,
    input: impl futures_util::Stream<Item = Result<Bytes>>,
    limit: u64,
    declared: Option<u64>,
) -> Result<Staged> {
    let cap_bytes = declared.unwrap_or(limit);
    let root = p.config().controller.state_dir.join("upload-staging");
    tokio::fs::create_dir_all(&root).await?;
    let enabled = p.storage_enabled();
    let mut reservation = UploadReservation::acquire(p, &root, limit, enabled)?;
    let file = Arc::new(tempfile::NamedTempFile::new_in(&root)?);
    let mut output = tokio::fs::File::from_std(file.reopen()?);
    let mut input = std::pin::pin!(input);
    let mut bytes = 0u64;
    let mut digest = Sha256::new();
    let started = tokio::time::Instant::now();
    let mut last_byte = started;
    loop {
        let wait = next_upload_wait(started.elapsed(), last_byte.elapsed(), bytes, cap_bytes)
            .map_err(|_| fault(408, "Upload timed out; retry the file."))?;
        // The sleep is a recheck, not a failure. Dropping it leaves the body stream.
        let chunk = tokio::select! {
            biased;
            chunk = input.next() => chunk,
            _ = tokio::time::sleep(wait) => continue,
        };
        let Some(chunk) = chunk else { break };
        let chunk = chunk?;
        if chunk.is_empty() {
            continue;
        }
        last_byte = tokio::time::Instant::now();
        bytes = bytes.saturating_add(chunk.len() as u64);
        anyhow::ensure!(bytes <= limit, fault(413, "file exceeds the upload limit"));
        if enabled {
            reservation.check(p, &root)?;
        }
        digest.update(&chunk);
        output.write_all(&chunk).await.map_err(upload_io_error)?;
        reservation.written(chunk.len() as u64);
    }
    output.flush().await.map_err(upload_io_error)?;
    output.sync_all().await.map_err(upload_io_error)?;
    Ok(Staged {
        file,
        bytes,
        sha256: crate::artifact::finish_sha256(digest),
    })
}

pub(super) async fn capabilities(State(p): State<Platform>, h: HeaderMap) -> Answer {
    let app = p.publisher(&h, None, "publish")?;
    let mut result = json!({"sessions":crate::dedicated::capabilities(),"diagnostic_events":{"version":1,"retention_hours":48},"server_diagnostics":crate::docker::diagnostics_capabilities(),"server_packaging":server_builds::capabilities(&p),"game_metadata":{"input_methods":metadata::INPUT_METHODS,"engines":metadata::ENGINES,"title_locked":true,"duplicate_titles":{"version":1,"confirm":"allow_duplicate_title","normalization":"trim-lowercase"},"orientations":["landscape","portrait"],"resolutions":["hd","native","game_managed"],"version":1,"title_max_chars":80,"description_max_chars":2000,"art_prompt_max_chars":4000,"author_model_max_chars":metadata::AUTHOR_MODEL_MAX_CHARS,"author_models":{"max_items":metadata::AUTHOR_MODELS_MAX,"max_chars":metadata::AUTHOR_MODEL_MAX_CHARS},"effort_level_max_chars":40,"estimated_prompts_max":1_000_000,"card_art_override":true},"native_delivery":{"version":1,"status":"preview","engine":"godot","platforms":infuser_native_protocol::PLATFORMS},"card_art":crate::card_art::capabilities(),"supported_engines":crate::publisher::supported_engines(),"sdk":crate::sdk_contract::with_peerjs(p.relay.is_some(), p.config().controller.peerjs_port.is_some()),"schema_version":1,"app_id":app,"architecture":std::env::consts::ARCH,"client_types":["web"],"play_modes":["solo","multiplayer"],"multiplayer":{"peer_hosted":p.relay.is_some(),"relayed":false,"dedicated":true,"persistent_world":true},"session_policy":"one_per_app","runtime_sessions":runtime::capabilities(),"presence":presence::capabilities(),"launch_intents":crate::launch_intent::capabilities(),"file_reuse":{"version":1},"max_file_bytes":limits::FILE_BYTES,"max_build_bytes":limits::BUILD_BYTES,"max_files":limits::FILE_COUNT,"cloud_saves":true,"unpublished_beta":{"version":1},"device_settings":crate::sdk_contract::device_settings(),"cloud_checkpoints":crate::cloud::capabilities(p.config().controller.cloud_save_budget_mb),"guest_mode":true,"sdk_path":"/_infuser/sdk.js"});
    let settings = &p.config().controller;
    if settings.accepts_target_1() {
        result["sdk_contract"] =
            crate::sdk_contract::target_contract(settings.recommends_target_1());
    }
    if settings.requires_target_1() {
        result["sdk_contract"]["required_target"] = json!(1);
        if settings.sdk_target_1 == crate::config::TargetRollout::RequireWebV1 {
            result["sdk_contract"]["eligibility"]["required_target_scope"] = json!("web_v1");
        }
    }
    let catalog = p.db.catalog()?;
    if let Some(build) = catalog
        .apps
        .get(&app)
        .and_then(|active| catalog.builds.get(&build_key(&app, &active.build)))
    {
        if let Some(target) = build.manifest.sdk.as_ref().and_then(|sdk| sdk.target) {
            result["sdk_contract"]["active_target"] = json!(target);
        }
        result["active_build"] = json!({
            "play_modes": build.manifest.play_modes,
            "server": build.server.is_some(),
        });
    }
    Ok(reply(result))
}
fn dropped_live_hosting(live: &platform::Build, next: &platform::Build) -> Option<Value> {
    let live_multiplayer = live
        .manifest
        .play_modes
        .contains(&crate::manifest::PlayMode::Multiplayer);
    let next_multiplayer = next
        .manifest
        .play_modes
        .contains(&crate::manifest::PlayMode::Multiplayer);
    let live_server = live.server.is_some();
    let next_server = next.server.is_some();
    let drops_multiplayer = live_multiplayer && !next_multiplayer;
    let drops_server = live_server && !next_server;
    if !drops_multiplayer && !drops_server {
        return None;
    }
    let dropped = match (drops_multiplayer, drops_server) {
        (true, true) => "multiplayer and the game server",
        (true, false) => "multiplayer",
        (false, true) => "the game server",
        (false, false) => unreachable!(),
    };
    Some(json!({
        "code": "drops_live_hosting",
        "message": format!(
            "This build drops {dropped} that the current live build has. Online matches will stop working unless that change is intentional."
        ),
        "live_play_modes": live.manifest.play_modes,
        "play_modes": next.manifest.play_modes,
        "live_server": live_server,
        "server": next_server,
    }))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BuildRequest {
    manifest: Manifest,
    server: Option<Game>,
    server_recipe: Option<crate::server_package::Recipe>,
    #[serde(default)]
    spa: bool,
    #[serde(default)]
    cross_origin_isolation: bool,
}
pub(super) async fn create_build(
    State(p): State<Platform>,
    Path((app, build)): Path<(String, String)>,
    h: HeaderMap,
    Json(body): Json<BuildRequest>,
) -> Answer {
    p.publisher(&h, Some(&app), "publish")?;
    ensure!(
        slug(&app) && slug(&build) && body.manifest.app_id == app,
        fault(400, "invalid or mismatched app/build ID")
    );
    body.manifest
        .validate()
        .map_err(|e| fault(400, &e.to_string()))?;
    ensure!(
        body.server.is_none() || body.server_recipe.is_none(),
        fault(400, "provide server or server_recipe, not both")
    );
    if let Some(recipe) = &body.server_recipe {
        if recipe.runtime == "executable" {
            let worker = p
                .executable
                .as_ref()
                .ok_or_else(|| fault(422, "executable packaging is unavailable"))?;
            ensure!(
                body.manifest.dedicated_sessions(),
                fault(422, "executable servers require managed WebSocket sessions")
            );
            worker
                .target
                .check_recipe(recipe)
                .and_then(|_| recipe.validate_limits(p.config()))
        } else {
            recipe.validate(p.config())
        }
        .map_err(|e| fault(422, &e.to_string()))?;
        ensure!(
            body.manifest
                .multiplayer
                .as_ref()
                .is_none_or(|m| m.mode == Mode::Dedicated
                    && m.transport == crate::manifest::Transport::Websocket),
            fault(
                422,
                "managed packaging currently supports ephemeral dedicated WebSocket servers"
            )
        );
    }
    if let Some(sdk) = &body.manifest.sdk {
        ensure!(
            sdk.target.is_none() || p.config().controller.accepts_target_1(),
            fault(
                422,
                "New SDK target 1 publications are disabled on this host."
            )
        );
        sdk.admit(&crate::sdk_contract::with_peerjs(
            p.relay.is_some(),
            p.config().controller.peerjs_port.is_some(),
        ))
        .map_err(|e| fault(422, &e.to_string()))?;
    }
    if let Some(m) = &body.manifest.multiplayer {
        ensure!(
            m.adapter.is_none() || p.config().controller.peerjs_port.is_some(),
            fault(422, "PeerJS is not configured on this Infuser")
        );
        ensure!(
            matches!(m.mode, Mode::Dedicated | Mode::PersistentWorld)
                || (m.mode == Mode::PeerHosted
                    && m.transport == crate::manifest::Transport::Webrtc
                    && m.max_players <= 8
                    && p.relay.is_some()),
            fault(
                422,
                "runtime unavailable: peer hosting needs configured WebRTC/TURN and at most 8 players; direct-only networking is unsupported"
            )
        );
    }
    let needs_server = body
        .manifest
        .multiplayer
        .as_ref()
        .is_some_and(|m| matches!(m.mode, Mode::Dedicated | Mode::PersistentWorld))
        || matches!(body.manifest.solo_runtime, Some(SoloRuntime::SharedServer));
    ensure!(
        needs_server == (body.server.is_some() || body.server_recipe.is_some()),
        fault(
            400,
            "server configuration must match the declared play modes"
        )
    );
    if let Some(server) = &body.server {
        ensure!(
            server.network != crate::config::NetworkPolicy::Isolated,
            fault(
                422,
                "isolated networking is reserved for managed executable recipes"
            )
        );
        let mut cfg = p.config().clone();
        cfg.games.clear();
        cfg.games.insert(app.clone(), server.clone());
        cfg.validate().map_err(|e| fault(400, &e.to_string()))?;
        if let Some(m) = &body.manifest.multiplayer {
            use crate::manifest::Transport;
            let compatible = match m.transport {
                Transport::Websocket => server.web,
                Transport::Tcp => !server.web && server.protocols.iter().any(|p| p == "tcp"),
                Transport::Udp => !server.web && server.protocols.iter().any(|p| p == "udp"),
                Transport::Webrtc => false,
            };
            ensure!(
                compatible,
                fault(
                    422,
                    "server protocol must match the declared multiplayer transport"
                )
            );
        }
    }
    // Reject a duplicate or a build whose files are still being removed
    // before dropping anything. The publishing lock is taken only for the
    // recheck and insert; retire_build locks it itself.
    let key = build_key(&app, &build);
    let at_cap = {
        let data = p.db.catalog()?;
        let pending: bool =
            p.db.connection
                .lock()
                .unwrap()
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM storage_pending_delete WHERE build_key=?1)",
                    [&key],
                    |r| r.get(0),
                )
                .map_err(anyhow::Error::from)?;
        ensure!(
            !pending,
            fault(
                503,
                "previous build removal is still being cleaned up; retry shortly"
            )
        );
        ensure!(
            !data.builds.contains_key(&key) && !data.server_builds.contains_key(&key),
            fault(
                409,
                "build already exists; inspect it or choose a new immutable build ID"
            )
        );
        data.builds
            .keys()
            .filter(|k| k.starts_with(&format!("{app}/")))
            .count()
            >= 12
    };
    if at_cap
        && p.storage_enabled()
        && let Err(error) = p.retire_capped_build(&app, &key)
    {
        p.warn_storage_cleanup(&error);
    }
    let _guard = p.publishing.lock().unwrap();
    p.db.edit_transaction(|d, tx| {
        let key = build_key(&app, &build);
        ensure!(
            !storage_pending(tx, &key)?,
            fault(
                503,
                "previous build removal is still being cleaned up; retry shortly"
            )
        );
        ensure!(
            !d.builds.contains_key(&key) && !d.server_builds.contains_key(&key),
            fault(
                409,
                "build already exists; inspect it or choose a new immutable build ID"
            )
        );
        ensure!(
            d.builds
                .keys()
                .filter(|k| k.starts_with(&format!("{app}/")))
                .count()
                < 12,
            fault(
                413,
                "remove an unused build before uploading another (12 per app); DELETE /api/publisher/apps/APP/builds/BUILD"
            )
        );
        if let Some(server) = &body.server {
            ensure!(
                !d.server_builds.iter().any(|(owner, job)| {
                    (job.recipe.runtime != "node" || !d.builds.contains_key(owner))
                        // Failed jobs ordinarily clear their artifact; only a
                        // matching, actually recorded image can be retired.
                        && job.artifact.as_ref().is_some_and(|image| image.image == server.image)
                }),
                fault(
                    409,
                    "this managed server image cannot be adopted by a manual build"
                )
            );
        }
        platform::storage_lifecycle::forget(tx, &key)?;
        platform::storage_lifecycle::touch(tx, &key, now())?;
        d.builds.insert(
            key.clone(),
            Build {
                manifest: body.manifest,
                server: body.server,
                spa: body.spa,
                cross_origin_isolation: body.cross_origin_isolation,
                ready: false,
                created: now(),
                files: Default::default(),
            },
        );
        if let Some(recipe) = body.server_recipe {
            let mut job=crate::server_package::Job::new(recipe);
            if job.recipe.runtime=="executable" {
                job.seal=Some(crate::server_package::Seal {base_image:p.executable_base().context("executable worker unavailable")?.into(),
                    recipe_version:crate::server_package::executable::VERSION,sha256:Default::default()});
            }
            d.server_builds.insert(key,job);
        }
        Ok(())
    })?;
    Ok(reply(
        json!({"app_id":app,"build_id":build,"state":"uploading"}),
    ))
}
pub(super) async fn build_status(
    State(p): State<Platform>,
    Path((app, build)): Path<(String, String)>,
    h: HeaderMap,
) -> Answer {
    p.publisher(&h, Some(&app), "publish")?;
    let d = p.db.read()?;
    let b = d
        .builds
        .get(&build_key(&app, &build))
        .ok_or_else(|| fault(404, "unknown build"))?;
    let mut result = json!(b);
    if let Some(sdk) = b.manifest.sdk.as_ref().filter(|sdk| sdk.target.is_some()) {
        result["sdk_contract"] = sdk.receipt();
    }
    if let Some(job) = d.server_builds.get(&build_key(&app, &build)) {
        result["server_build"] = json!({"state":job.state,"error":job.error});
    }
    result["publication_state"] = json!(if d
        .pending_promotions
        .get(&app)
        .is_some_and(|p| p.build == build)
    {
        if let Some(reason) = &d.pending_promotions[&app].failure {
            result["publication_failure"] = json!(reason);
            "failed"
        } else if p.draining(&d, &app).is_none() {
            "paused"
        } else {
            "queued"
        }
    } else if d.held_build(&app) == Some(build.as_str()) {
        "beta"
    } else if d.apps.get(&app).is_some_and(|a| a.build == build) {
        "published"
    } else if b.ready {
        "retained"
    } else {
        "uploading"
    });
    Ok(reply(result))
}
pub(super) async fn upload(
    State(p): State<Platform>,
    Path((app, build, path)): Path<(String, String, String)>,
    h: HeaderMap,
    axum::Extension(staged): axum::Extension<publication::Staged>,
    axum::Extension(mutation): axum::Extension<Arc<publication::Mutation>>,
) -> Answer {
    p.publisher(&h, Some(&app), "publish")?;
    ensure!(
        slug(&app) && slug(&build) && valid_path(&path),
        fault(400, "invalid artifact path")
    );
    let bytes = staged.bytes;
    commit_file(p, app, build, path.clone(), staged, mutation).await?;
    Ok(reply(json!({"path":path,"bytes":bytes})))
}

fn writable_build<'a>(data: &'a platform::Data, key: &str) -> Result<&'a Build> {
    let b = data
        .builds
        .get(key)
        .ok_or_else(|| fault(404, "create the build first"))?;
    ensure!(!b.ready, fault(409, "published builds are immutable"));
    ensure!(
        data.server_builds
            .get(key)
            .is_none_or(|j| j.state == crate::server_package::Phase::Uploading),
        fault(
            409,
            "paired build inputs are sealed; upload a new build to change them"
        )
    );

    Ok(b)
}

async fn commit_file(
    p: Platform,
    app: String,
    build: String,
    path: String,
    staged: Staged,
    mutation: Arc<Mutation>,
) -> Result<()> {
    tokio::task::spawn_blocking(move || -> Result<()> {
        let _mutation = mutation;
        let upload = p
            .activity
            .begin(crate::product_metrics::AttemptKind::Upload);
        if path == crate::card_art::PATH {
            crate::card_art::validate(&std::fs::read(staged.file.path())?)
                .map_err(|e| fault(422, &format!("{e:#}")))?;
        }
        let dir = p.root().join(&app).join(&build);
        let target = dir.join(&path);
        std::fs::create_dir_all(target.parent().unwrap())?;
        let _guard = p.publishing.lock().unwrap();
        let data = p.db.catalog()?;
        let key = build_key(&app, &build);
        let b = writable_build(&data, &key)?;
        let prior = b.files.get(&path).copied().unwrap_or(0);
        let size = staged.bytes;
        ensure!(
            b.files.len() < limits::FILE_COUNT || b.files.contains_key(&path),
            fault(413, "too many files")
        );
        ensure!(
            b.files.values().sum::<u64>() - prior + size <= limits::BUILD_BYTES,
            fault(
                413,
                &format!("build exceeds {} MiB", limits::BUILD_BYTES / limits::MIB)
            )
        );
        ensure!(
            server_builds::content_bytes(&data) - prior + size
                <= p.config().controller.content_budget_mb * 1024 * 1024,
            fault(507, "installation content budget is full; remove an unused build or wait for eligible storage cleanup")
        );
        p.ensure_publish_disk(size)?;
        std::fs::rename(staged.file.path(), &target)?;
        std::fs::File::open(target.parent().unwrap())?.sync_all()?;
        p.db.record_build_file(&key, path, size)?;
        upload.succeed();
        Ok(())
    })
    .await
    .map_err(|e| fault(500, &format!("upload worker failed: {e}")))?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReuseRequest {
    files: Vec<crate::artifact::ReuseFile>,
}

pub(super) async fn reuse(
    State(p): State<Platform>,
    Path((app, build)): Path<(String, String)>,
    h: HeaderMap,
    axum::Extension(mutation): axum::Extension<Arc<Mutation>>,
    Json(request): Json<ReuseRequest>,
) -> Answer {
    let publisher = p.publisher_email(&h, &app)?;
    ensure!(
        slug(&app) && slug(&build),
        fault(400, "invalid app/build ID")
    );
    ensure!(
        (1..=limits::REUSE_BATCH).contains(&request.files.len()),
        fault(400, "invalid reuse batch size")
    );
    let mut paths = std::collections::BTreeSet::new();
    let mut total = 0;
    for file in &request.files {
        ensure!(
            valid_path(&file.path) && paths.insert(&file.path),
            fault(400, "invalid or duplicate artifact path")
        );
        ensure!(
            file.sha256.len() == 64
                && file
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            fault(400, "expected a lowercase SHA-256 digest")
        );
        ensure!(
            file.bytes <= limits::FILE_BYTES,
            fault(413, "file exceeds the upload limit")
        );
        total += file.bytes;
        ensure!(
            total <= limits::BUILD_BYTES,
            fault(413, "reuse batch exceeds the build limit")
        );
    }

    let data = p.db.catalog()?;
    writable_build(&data, &build_key(&app, &build))?;
    // A beta-only app also points its current build at the held beta. Never
    // let the published fallback bypass the owner check in that case.
    let held = data.held_build(&app);
    let beta = held.filter(|_| {
        publisher
            .as_deref()
            .is_some_and(|email| data.beta_owner(&app, email))
    });
    let published = data
        .apps
        .get(&app)
        .map(|a| a.build.as_str())
        .filter(|id| Some(*id) != held);
    let mut reused = Vec::new();
    for file in request.files {
        for id in [beta, published].into_iter().flatten() {
            let Some(source) = data.builds.get(&build_key(&app, id)) else {
                continue;
            };
            if !source.ready || source.files.get(&file.path) != Some(&file.bytes) {
                continue;
            }
            let path = p.root().join(&app).join(id).join(&file.path);
            let Some(staged) = stage_candidate(&p, &path, file.bytes).await? else {
                continue;
            };
            if staged.bytes != file.bytes || staged.sha256 != file.sha256 {
                continue;
            }
            commit_file(
                p.clone(),
                app.clone(),
                build.clone(),
                file.path.clone(),
                staged,
                mutation.clone(),
            )
            .await?;
            reused.push(file.path);
            break;
        }
    }
    Ok(reply(json!({"reused":reused})))
}

// Hash the exact bytes being copied, outside the publication lock. Only a
// missing or stale source is a miss. Disk errors must stop publication.
async fn stage_candidate(
    p: &Platform,
    path: &std::path::Path,
    bytes: u64,
) -> Result<Option<Staged>> {
    use tokio::io::AsyncReadExt;
    let metadata = match tokio::fs::symlink_metadata(path).await {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if !metadata.is_file() || metadata.len() != bytes {
        return Ok(None);
    }
    let file = match tokio::fs::File::open(path).await {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let chunks = futures_util::stream::try_unfold(file, |mut file| async move {
        let mut buffer = vec![0; 64 * 1024];
        let n = file.read(&mut buffer).await?;
        buffer.truncate(n);
        Ok::<_, anyhow::Error>((n != 0).then(|| (Bytes::from(buffer), file)))
    });
    Ok(Some(
        stage(p, chunks, limits::FILE_BYTES, Some(bytes)).await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Promotion {
    #[serde(default = "yes")]
    listed: bool,
    /// First publication only. An update never consults this flag.
    #[serde(default)]
    allow_duplicate_title: bool,
    /// Hold the build for the uploading member instead of publishing it.
    #[serde(default)]
    beta: bool,
    /// Only an explicit rollback can move the active game to an older SDK.
    #[serde(default)]
    allow_sdk_downgrade: bool,
}
pub(super) async fn publish(
    State(p): State<Platform>,
    Path((app, build)): Path<(String, String)>,
    h: HeaderMap,
    axum::Extension(mutation): axum::Extension<Arc<publication::Mutation>>,
    body: Option<Json<Promotion>>,
) -> Answer {
    p.publisher(&h, Some(&app), "publish")?;
    let beta = body.as_ref().is_some_and(|request| request.beta);
    let publisher = p.publisher_email(&h, &app)?;
    let beta_owner = if beta {
        Some(publisher.clone().ok_or_else(|| {
            fault(
                422,
                "This connection is not tied to a member, so it cannot upload an unpublished beta.",
            )
        })?)
    } else {
        None
    };
    tokio::task::spawn_blocking(move || -> Answer {
    let _mutation = mutation;
    let publish = p
        .activity
        .begin(crate::product_metrics::AttemptKind::Publish);
    let allow_downgrade = body.as_ref().is_some_and(|b| b.allow_sdk_downgrade);
    let icons=p.validate_promotion(&app, &build, !beta && allow_downgrade)?;
    // Files cannot change while this request holds the per-app lock. Compress
    // before the publication lock so player launches are not stalled.
    p.precompress_build(&app, &build)?;
    let _guard = p.publishing.lock().unwrap();
    let allow_duplicate = body.as_ref().is_some_and(|b| b.allow_duplicate_title);
    let listed = body.as_ref().is_none_or(|b| b.listed);
    let duplicates = {
        let data = p.db.catalog()?;
        let manifest_title = data
            .builds
            .get(&build_key(&app, &build))
            .ok_or_else(|| fault(404, "unknown build"))?
            .manifest
            .title
            .clone();
        if games::new_publication(&data, &app) {
            games::duplicate_matches(
                &data,
                &app,
                &manifest_title,
                publisher.as_deref().unwrap_or(""),
            )
        } else {
            Vec::new()
        }
    };
    if !duplicates.is_empty() && !allow_duplicate {
        publish.disarm();
        return Ok(games::duplicate_conflict(&duplicates));
    }
    let hosting_warning = {
        let data = p.db.catalog()?;
        match (
            data.apps
                .get(&app)
                .and_then(|active| data.builds.get(&build_key(&app, &active.build))),
            data.builds.get(&build_key(&app, &build)),
        ) {
            (Some(live), Some(next)) => dropped_live_hosting(live, next),
            _ => None,
        }
    };
    let state = if let Some(owner) = beta_owner {
        p.hold_beta(&app, &build, &owner)?
    } else {
        p.promote(&app, &build, listed, allow_downgrade, &icons)?
    };
    publish.succeed();
    let slug = p.db.catalog()?.game_urls[&app].slug.clone();
    let mut published = json!({"app_id":app,"build_id":build,"branch":"default","state":state,"slug":slug,"url":format!("https://{}/games/{slug}",p.domain())});
    let mut warnings = Vec::new();
    if !duplicates.is_empty() {
        warnings.push(json!({"code":"duplicate_title","matches":duplicates}));
    }
    if let Some(warning) = hosting_warning {
        warnings.push(warning);
    }
    if !warnings.is_empty() {
        published["warnings"] = json!(warnings);
    }
    let mut response = reply(published);
    if state == "queued" {
        *response.status_mut() = StatusCode::ACCEPTED;
    }
    Ok(response)
    }).await.map_err(|e| fault(500, &format!("publication worker failed: {e}")))?
}
pub(super) fn supported_server(build: &Build) -> bool {
    build.server.as_ref().is_none_or(|g| {
        g.network != crate::config::NetworkPolicy::Isolated
            || (build.manifest.dedicated_sessions()
                && crate::server_package::local_image_id(&g.image))
    })
}

fn needs_upgrade(build: &platform::Build, policy: crate::config::TargetRollout) -> bool {
    build
        .manifest
        .sdk
        .as_ref()
        .and_then(|sdk| sdk.target)
        .is_none()
        && crate::sdk_contract::target_scope(
            &build.manifest,
            build.files.keys().map(String::as_str),
        )
        .required(policy)
}

impl Platform {
    // The caller holds the per-app mutation lock. Files cannot change while the
    // expensive validation runs, but players can still renew and forward frames.
    fn validate_promotion(
        &self,
        app: &str,
        build: &str,
        rollback: bool,
    ) -> Result<BTreeMap<String, Vec<u8>>> {
        let key = build_key(app, build);
        let data = self.db.catalog()?;
        let b = data
            .builds
            .get(&key)
            .ok_or_else(|| fault(404, "unknown build"))?;
        ensure!(
            supported_server(b),
            fault(422, "this build needs an executable-capable host")
        );
        anyhow::ensure!(
            b.files.contains_key("index.html"),
            fault(422, "web build needs index.html")
        );
        let index = std::fs::symlink_metadata(self.root().join(&key).join("index.html"));
        ensure!(
            index.is_ok_and(|file| file.is_file() && file.len() == b.files["index.html"]),
            fault(422, "web entry is missing or incomplete")
        );
        if let Some(sdk) = &b.manifest.sdk {
            ensure!(
                sdk.target.is_none() || self.config().controller.accepts_target_1(),
                fault(
                    422,
                    "New SDK target 1 publications are disabled on this host."
                )
            );
            sdk.admit(&crate::sdk_contract::with_peerjs(
                self.relay.is_some(),
                self.config().controller.peerjs_port.is_some(),
            ))
            .map_err(|e| fault(422, &e.to_string()))?;
        }
        if let Some(size) = b.files.get(crate::card_art::PATH) {
            anyhow::ensure!(
                *size <= crate::card_art::MAX_BYTES as u64,
                fault(422, "card hero exceeds 250 KiB")
            );
            let bytes = std::fs::read(self.root().join(&key).join(crate::card_art::PATH))?;
            crate::card_art::validate(&bytes).map_err(|e| fault(422, &format!("{e:#}")))?;
        }
        crate::native::validate(&self.root().join(&key), &b.files, b.manifest.sdk.as_ref())
            .map_err(|e| fault(422, &format!("{e:#}")))?;
        // The manifest arrives before the export. Only now can HTTP publishers
        // and old CLIs be checked against the same formats as the current CLI.
        if needs_upgrade(b, self.config().controller.sdk_target_1) {
            let retained = b.ready
                && data.held_build(app) != Some(build)
                && data.apps.get(app).is_some_and(|a| a.build != build)
                && platform::storage_lifecycle::was_live(
                    &self.db.connection.lock().unwrap(),
                    &key,
                )?;
            ensure!(rollback, fault(422, crate::sdk_contract::TARGET_REQUIRED));
            ensure!(
                retained,
                fault(
                    422,
                    "Rollback requires a different retained build recorded as live. At first upgrade only the active release could be verified. Choose a verified build or follow docs/sdk-upgrades.md."
                )
            );
        }
        let icons = sdk_progress::icons(&self.root().join(&key), b)?;
        if !icons.is_empty() {
            self.ensure_publish_disk_for(icons.values().map(|v| v.len() as u64).sum())?;
        }
        Ok(icons)
    }
    fn precompress_build(&self, app: &str, build: &str) -> Result<()> {
        let key = build_key(app, build);
        let files = self
            .db
            .catalog()?
            .builds
            .get(&key)
            .ok_or_else(|| fault(404, "unknown build"))?
            .files
            .clone();
        let _compression = self.compression_io.lock().unwrap();
        let reserve = self
            .reserve_bytes()
            .saturating_add(if self.storage_enabled() {
                limits::ADMISSION_SLOTS as u64 * limits::FILE_BYTES
            } else {
                0
            });
        crate::precompress::ensure(
            &self.root().join(&key),
            &files,
            reserve,
            &crate::precompress::stamp_path(&self.config().controller.state_dir, &key),
            true,
        )?;
        Ok(())
    }
    /// Fills in siblings for builds that were published before compression
    /// existed. A repeat call keeps the copies it already wrote.
    pub fn precompress_ready(&self) -> Result<()> {
        self.precompress_ready_with(|_| {})
    }
    /// Same pass, with a hook before each file that still needs work.
    pub fn precompress_ready_with(&self, mut before_file: impl FnMut(&str)) -> Result<()> {
        let ready: Vec<_> = self
            .db
            .catalog()?
            .builds
            .iter()
            .filter(|(_, build)| build.ready)
            .map(|(key, _)| key.clone())
            .collect();
        let reserve = self
            .reserve_bytes()
            .saturating_add(if self.storage_enabled() {
                limits::ADMISSION_SLOTS as u64 * limits::FILE_BYTES
            } else {
                0
            });
        for key in ready {
            let Some((app, _)) = key.split_once('/') else {
                continue;
            };
            let Ok(_app) = self.app_lock(app).try_lock_owned() else {
                continue;
            };
            let current = self.db.catalog()?;
            let Some(build) = current.builds.get(&key).filter(|b| b.ready) else {
                continue;
            };
            let files = build.files.clone();
            let dir = self.root().join(&key);
            if !dir.is_dir() {
                continue;
            }
            let _compression = self.compression_io.lock().unwrap();
            if let Err(error) = crate::precompress::ensure_during(
                &dir,
                &files,
                reserve,
                &crate::precompress::stamp_path(&self.config().controller.state_dir, &key),
                false,
                &mut before_file,
            ) {
                tracing::warn!(%error, build = %key, "left an existing build uncompressed");
            }
        }
        Ok(())
    }
    /// One file at a time, on a thread the async runtime does not own.
    /// Listening and `/healthz` do not wait for it.
    pub fn spawn_precompress_backfill(&self) {
        let platform = self.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("precompress".into())
            .spawn(move || {
                // Linux applies this nice value to the calling thread only.
                if let Err(error) = rustix::process::nice(19) {
                    tracing::warn!(%error, "precompression kept normal scheduling priority");
                }
                if let Err(error) = platform.precompress_ready() {
                    tracing::warn!(%error, "precompression backfill stopped");
                }
            })
        {
            tracing::warn!(%error, "precompression backfill did not start");
        }
    }
    fn publication_event(&self, app: &str, build: &str, state: &str, reason: &str) {
        let mut previous = self.publication_events.lock().unwrap();
        if state == "published" {
            previous.remove(app);
        } else {
            let value = (build.to_owned(), state.to_owned(), reason.to_owned());
            if previous.get(app) == Some(&value) {
                return;
            }
            previous.insert(app.into(), value);
        }
        let mut data = json!({"state":state});
        if state == "queued" {
            data["queued_reason"] = reason.into();
        } else if state == "failed" {
            data["reason"] = reason.into();
        }
        self.controller
            .timeline
            .record(crate::timeline::Event::server(
                "game.publication",
                crate::timeline::ContextFields {
                    app: app.into(),
                    build: build.into(),
                    ..Default::default()
                },
                data,
                true,
            ));
    }
    // Callers hold the publication lock. A beta does not replace the live build
    // or start its shared server. A new game is stored unlisted; an update only
    // records the held build.
    fn hold_beta(&self, app: &str, build: &str, owner: &str) -> Result<&'static str> {
        let key = build_key(app, build);
        self.db.edit_transaction(|d, tx| {
            let staged = d
                .builds
                .get(&key)
                .cloned()
                .ok_or_else(|| fault(404, "unknown build"))?;
            ensure!(
                staged.server.is_none() && !d.server_builds.contains_key(&key),
                fault(
                    422,
                    "An unpublished beta cannot include a shared server. Publish the game when that server should start."
                )
            );
            ensure!(
                d.apps
                    .get(app)
                    .is_none_or(|game| game.build != build)
                    || matches!(d.beta_kind(app), platform::BetaKind::New),
                fault(
                    409,
                    "this build is already published; upload a new build to test an unpublished beta"
                )
            );
            crate::game_urls::assign(d, app, &staged.manifest.title);
            let display = metadata::title(d, app, &staged.manifest.title).to_owned();
            for credential in d.credentials.values_mut().filter(|credential| {
                credential.app == app && credential.role == "publish" && credential.label == "Existing game"
            }) {
                credential.label = display.clone();
            }
            d.builds.get_mut(&key).unwrap().ready = true;
            let fresh = !d.apps.contains_key(app)
                || matches!(d.beta_kind(app), platform::BetaKind::New);
            if d.held_build(app) != Some(build) {platform::progress::clear_beta(tx,app)?;}
            if let Some(previous) = d
                .betas
                .get(app)
                .map(|beta| beta.build.clone())
                .filter(|previous| previous != build)
            {
                for launch in d
                    .launches
                    .values_mut()
                    .filter(|launch| launch.app == app && launch.build == previous)
                {
                    launch.end(now(), platform::LaunchEnd::BuildRemoved);
                }
            }
            if fresh {
                d.tags.entry(app.into()).or_insert(staged.manifest.tags.clone());
                d.apps.insert(
                    app.into(),
                    App {
                        publication: None,
                        build: build.into(),
                        updated: now(),
                        listed: false,
                    },
                );
            }
            d.betas.insert(
                app.into(),
                platform::Beta {
                    build: build.into(),
                    owner: owner.into(),
                    updated: now(),
                },
            );
            platform::storage_lifecycle::mark_success(tx, &key, now())?;
            Ok(())
        })?;
        self.publication_event(app, build, "beta", "");
        Ok("beta")
    }
    // Callers hold the publication lock, also used by player launches. Never switch
    // the client pointer while its shared server is still on the previous build.
    fn promote(
        &self,
        app: &str,
        build: &str,
        listed: bool,
        allow_sdk_downgrade: bool,
        icons: &BTreeMap<String, Vec<u8>>,
    ) -> Result<&'static str> {
        let key = build_key(app, build);
        let (state, reason) = self.db.edit_transaction(|d, tx| {
            let b = d
                .builds
                .get(&key)
                .ok_or_else(|| fault(404, "unknown build"))?
                .clone();
            // Recheck the live target in the activation transaction, including
            // queued promotions. A beta by itself cannot replace the live game.
            let active_target = d.apps.get(app)
                .and_then(|active|d.builds.get(&build_key(app,&active.build)))
                .and_then(|active|active.manifest.sdk.as_ref()?.target);
            let next_target = b.manifest.sdk.as_ref().and_then(|sdk|sdk.target);
            ensure!(
                next_target >= active_target || (allow_sdk_downgrade
                    && d.held_build(app) != Some(build)
                    && platform::storage_lifecycle::was_live(tx, &key)?),
                fault(409, "Restore the active SDK target or explicitly confirm a rollback to a previously live build with allow_sdk_downgrade.")
            );
            anyhow::ensure!(
                d.server_builds.get(&key).is_none_or(|j| j.state
                    == crate::server_package::Phase::Ready
                    && b.server.is_some()),
                fault(409, "server packaging has not passed readiness checks")
            );
            crate::game_urls::assign(d, app, &b.manifest.title);
            // Placeholder connection labels follow the Library name, including an admin lock.
            let display = metadata::title(d, app, &b.manifest.title).to_owned();
            for credential in d
                .credentials
                .values_mut()
                .filter(|c| c.app == app && c.role == "publish" && c.label == "Existing game")
            {
                credential.label = display.clone();
            }
            if let Some(sdk) = b.manifest.sdk.as_ref().filter(|s| s.target.is_some())
                && !sdk.features.awards().is_empty()
                && !platform::storage_lifecycle::was_live(tx, &key)?
            {
                let current = d.apps.get(app)
                    .filter(|_| !matches!(d.beta_kind(app), platform::BetaKind::New))
                    .and_then(|a|d.builds.get(&build_key(app, &a.build)))
                    .and_then(|b|b.manifest.sdk.as_ref());
                platform::progress::check_awards(tx, app, current.map(|s| &s.features), &sdk.features)?;
            }
            let changes_server = b.server.is_some()
                || d.apps
                    .get(app)
                    .is_some_and(|a| d.builds[&build_key(app, &a.build)].server.is_some());
            let running = self
                .controller
                .snapshot()
                .games
                .get(app)
                .is_some_and(|i| i.reserved());
            if ((changes_server && running) || self.peers.active(app, now()))
                && d.apps.get(app).is_none_or(|a| a.build != build)
            {
                d.builds.get_mut(&key).unwrap().ready = true;
                d.pending_promotions.insert(
                    app.into(),
                    platform::PendingPromotion {
                        build: build.into(),
                        listed,
                        queued_at: now(),
                        allow_sdk_downgrade,
                        failure: None,
                    },
                );
                platform::storage_lifecycle::touch(tx, &key, now())?;
                return Ok((
                    "queued",
                    if changes_server && running {
                        "server_running"
                    } else {
                        "peers_active"
                    },
                ));
            }
            if let Some(sdk) = b.manifest.sdk.as_ref().filter(|s| s.target.is_some()) {
                platform::progress::activate(tx, app, &sdk.features, icons)?;
                d.sdk_art_bytes = platform::progress::art_bytes(tx)?;
                ensure!(
                    server_builds::content_bytes(d)
                        <= self.config().controller.content_budget_mb * limits::MIB,
                    fault(507, "Installation content budget is full.")
                );
            }
            if let Some(server) = b.server {
                if server.network == crate::config::NetworkPolicy::Isolated {
                    d.credentials.remove(&format!("server-{app}"));
                } else {
                    let keys = self.config().controller.state_dir.join("server-keys");
                    std::fs::create_dir_all(&keys)?;
                    let path = keys.join(app);
                    let token = if path.exists() {
                        std::fs::read_to_string(&path)?
                    } else {
                        use std::io::Write;
                        use std::os::unix::fs::OpenOptionsExt;
                        let token = secret();
                        let mut f = std::fs::OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .mode(0o600)
                            .open(path)?;
                        f.write_all(token.as_bytes())?;
                        f.sync_all()?;
                        token
                    };
                    let id = format!("server-{app}");
                    // Rewriting the same server pass keeps the original created time.
                    let created = d
                        .credentials
                        .get(&id)
                        .map(|existing| existing.created)
                        .unwrap_or_else(|| Some(now()));
                    d.credentials.insert(
                        id,
                        platform::Credential {
                            app: app.into(),
                            role: "server".into(),
                            label: "container admission".into(),
                            hash: hash(&token),
                            owner: None,
                            created,
                        },
                    );
                }
                self.controller.register(app, server)?;
            }
            d.builds.get_mut(&key).unwrap().ready = true;
            d.tags.entry(app.into()).or_insert(b.manifest.tags);
            d.apps.insert(
                app.into(),
                App {
                    publication: Some(secret()),
                    build: build.into(),
                    updated: now(),
                    listed: listed && !d.admin_hidden_apps.contains(app),
                },
            );
            d.pending_promotions.remove(app);
            // Publishing a different build never opts into changing the beta.
            // Clear only the promoted beta or a dangling reference.
            let held = d.held_build(app).map(str::to_owned);
            if let Some(held_id) = held.filter(|held_id| {
                held_id == build || !d.builds.contains_key(&build_key(app, held_id))
            }) {
                d.betas.remove(app);
                platform::delete_beta_saves(tx, app)?;
                for launch in d
                    .launches
                    .values_mut()
                    .filter(|launch| launch.app == app && launch.build == held_id && launch.beta)
                {
                    launch.end(now(), platform::LaunchEnd::Ended);
                }
            }
            platform::storage_lifecycle::mark_success(tx, &key, now())?;
            platform::storage_lifecycle::record_live(tx, &key)?;
            Ok(("published", ""))
        })?;
        self.publication_event(app, build, state, reason);
        Ok(state)
    }
    /// The catalog is publication intent; controller state is recoverable runtime
    /// accounting. Repair either side of an interrupted promotion or retirement.
    pub fn reconcile_publications(&self) -> Result<()> {
        self.expire_visits()?;
        self.sync_deployments()?;
        let _guard = self.publishing.lock().unwrap();
        recovery::expire(self)?;
        let data = self.db.read()?;
        let mut desired: BTreeMap<_, _> = data
            .apps
            .iter()
            .filter(|(id, _)| !matches!(data.beta_kind(id), platform::BetaKind::New))
            .filter_map(|(id, app)| {
                data.builds
                    .get(&build_key(id, &app.build))
                    .and_then(|b| b.server.clone())
                    .map(|s| (id.clone(), s))
            })
            .collect();
        for (id, dep) in &data.deployments {
            if let Some(server) = data
                .builds
                .get(&build_key(&dep.app, &dep.active.build))
                .and_then(|b| b.server.clone())
            {
                let directory = self.config().controller.state_dir.join("server-sources");
                std::fs::create_dir_all(&directory)?;
                let path = directory.join(id);
                if std::fs::read_to_string(&path).ok().as_deref() != Some(&dep.app) {
                    crate::private_file::replace(&path, dep.app.as_bytes())?;
                }
                desired.insert(id.clone(), server);
            }
        }
        let state = self.controller.snapshot();
        for id in state.published_games.keys() {
            if !desired.contains_key(id) {
                self.controller.stop(id)?;
                self.controller.unregister(id)?;
            }
        }
        for (id, server) in desired {
            if state
                .games
                .get(&id)
                .is_some_and(|i| i.spec != server && i.reserved())
            {
                self.controller.stop(&id)?;
            } else if state.published_games.get(&id) != Some(&server) {
                self.controller.register(&id, server)?;
            }
        }
        Ok(())
    }
    // Borrowed deployments follow the already published source through
    // sync_deployments. Only a home publication can be paused by SDK policy.
    pub(super) fn draining<'a>(
        &self,
        data: &'a platform::Data,
        id: &str,
    ) -> Option<&'a platform::PendingPromotion> {
        let pending = data.pending_promotions.get(id)?;
        if pending.failure.is_some() {
            return None;
        }
        if let Some(dep) = data.deployments.get(id) {
            let source = data.apps.get(&dep.app)?;
            if !supported_server(data.builds.get(&build_key(&dep.app, &source.build))?) {
                return None;
            }
            return (source.build == pending.build && source.build != dep.active.build)
                .then_some(pending);
        }
        let build = data.builds.get(&build_key(id, &pending.build))?;
        let settings = &self.config().controller;
        if (!settings.accepts_target_1()
            && build.manifest.sdk.as_ref().and_then(|s| s.target).is_some())
            || (!pending.allow_sdk_downgrade && needs_upgrade(build, settings.sdk_target_1))
        {
            return None;
        }
        Some(pending)
    }

    // The app lock spans validation and activation. Compare the entire request
    // in the transaction as well, so cancellation/replacement wins.
    fn fail_pending(
        &self,
        app: &str,
        expected: &platform::PendingPromotion,
        reason: &str,
    ) -> Result<()> {
        if self.db.edit(|d| {
            if let Some(q) = d.pending_promotions.get_mut(app)
                && q == expected
            {
                q.failure = Some(reason.into());
                return Ok(true);
            }
            Ok(false)
        })? {
            self.publication_event(app, &expected.build, "failed", reason);
        }
        Ok(())
    }

    // A policy restart can unpause a candidate while a match is still running.
    // Validate once before opening the listeners, never on each admission.
    pub(super) fn check_pending_on_open(&self) -> Result<()> {
        let data = self.db.catalog()?;
        for (id, pending) in &data.pending_promotions {
            if !data.deployments.contains_key(id)
                && self.draining(&data, id).is_some()
                && let Err(error) =
                    self.validate_promotion(id, &pending.build, pending.allow_sdk_downgrade)
            {
                self.fail_pending(id, pending, "validation")?;
                tracing::warn!(app=id,%error,"Queued game update failed startup validation");
            }
        }
        Ok(())
    }

    pub fn activate_pending(&self) -> Result<()> {
        let snapshot = self.db.catalog()?;
        for (id, candidate) in &snapshot.pending_promotions {
            if snapshot.deployments.contains_key(id) || self.draining(&snapshot, id).is_none() {
                continue;
            }
            let app = id.clone();
            let promotion = candidate.clone();
            let Ok(_app) = self.app_lock(&app).try_lock_owned() else {
                continue;
            };
            if self
                .controller
                .snapshot()
                .games
                .get(&app)
                .is_some_and(|i| i.reserved())
            {
                continue;
            }
            // Persisted requests survive restarts. Mark a failed candidate once.
            let icons = match self.validate_promotion(
                &app,
                &promotion.build,
                promotion.allow_sdk_downgrade,
            ) {
                Ok(icons) => icons,
                Err(error) => {
                    self.fail_pending(&app, &promotion, "validation")?;
                    tracing::warn!(app, %error, "Queued game update failed validation");
                    continue;
                }
            };
            let _guard = self.publishing.lock().unwrap();
            // Unpublish can cancel a pending update between snapshots.
            if self.db.read()?.pending_promotions.get(&app) != Some(&promotion) {
                continue;
            }
            match self.promote(
                &app,
                &promotion.build,
                promotion.listed,
                promotion.allow_sdk_downgrade,
                &icons,
            ) {
                Ok("published") => {
                    tracing::info!(app, build = promotion.build, "Activated queued game update")
                }
                Ok(_) => {}
                Err(error) => {
                    // Registration precedes the catalog commit. Restore the live
                    // pair before admitting players if the transaction failed.
                    let catalog = self.db.catalog()?;
                    if let Some(live) = catalog.apps.get(&app)
                        && let Some(server) = catalog.builds[&build_key(&app, &live.build)]
                            .server
                            .as_ref()
                        && self.controller.snapshot().published_games.get(&app) != Some(server)
                    {
                        self.controller.register(&app, server.clone())?;
                    }
                    self.fail_pending(&app, &promotion, "activation")?;
                    tracing::warn!(app,error=%error,"Queued game update could not activate")
                }
            }
        }
        Ok(())
    }
}
pub(super) async fn unpublish(
    State(p): State<Platform>,
    Path(app): Path<String>,
    h: HeaderMap,
) -> Answer {
    p.publisher(&h, Some(&app), "publish")?;
    let _guard = p.publishing.lock().unwrap();
    p.peers.end(&app);
    if p.controller.snapshot().games.contains_key(&app) {
        p.controller.stop(&app)?;
    }
    p.db.edit_transaction(|d, tx| {
        d.apps.remove(&app);
        d.pending_promotions.remove(&app);
        d.betas.remove(&app);
        platform::delete_beta_saves(tx, &app)?;
        for l in d.launches.values_mut().filter(|l| l.app == app) {
            l.end(now(), platform::LaunchEnd::Unpublished);
        }
        Ok(())
    })?;
    Ok(reply(json!({"ok":true})))
}
pub(super) async fn discard_beta(
    State(p): State<Platform>,
    Path(app): Path<String>,
    h: HeaderMap,
) -> Answer {
    p.publisher(&h, Some(&app), "publish")?;
    let build = {
        let _guard = p.publishing.lock().unwrap();
        p.db.edit_transaction(|d, tx| {
            let beta = d
                .betas
                .get(&app)
                .cloned()
                .ok_or_else(|| fault(404, "This game has no unpublished beta."))?;
            let kind = d.beta_kind(&app);
            if d.pending_promotions
                .get(&app)
                .is_some_and(|pending| pending.build == beta.build)
            {
                d.pending_promotions.remove(&app);
            }
            d.betas.remove(&app);
            platform::delete_beta_saves(tx, &app)?;
            for launch in d
                .launches
                .values_mut()
                .filter(|launch| launch.app == app && launch.build == beta.build)
            {
                launch.end(now(), platform::LaunchEnd::BuildRemoved);
            }
            if matches!(kind, platform::BetaKind::New) {
                d.apps.remove(&app);
            }
            Ok(beta.build)
        })?
    };
    if let Err(error) = p.retire_build(&app, &build, now(), BuildRemoval::Manual) {
        tracing::warn!(app, build, %error, "unpublished beta files stayed on disk");
    }
    Ok(reply(json!({"ok":true,"discarded":build})))
}
// Catalog retirement and a durable filesystem cleanup intent are one transaction.
fn storage_pending(tx: &rusqlite::Transaction<'_>, key: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM storage_pending_delete WHERE build_key=?1)",
        [key],
        |r| r.get(0),
    )?)
}

enum BuildRemoval {
    Manual,
    /// Periodic cleaner. Delete mode only, and only age-eligible candidates.
    Automatic,
    /// Create-build at the 12-build cap. Same pins and pending-delete path
    /// as automatic cleanup, without the age wait or the report-mode skip.
    Cap,
}

impl Platform {
    // Callers hold the app mutation lock, or try-lock it before calling.
    // The publishing lock coordinates catalog retirement with launches and
    // publication; physical IO follows it.
    fn retire_build(
        &self,
        app: &str,
        build: &str,
        time: u64,
        removal: BuildRemoval,
    ) -> Result<bool> {
        let key = build_key(app, build);
        let _guard = self.publishing.lock().unwrap();
        let state = self.controller.snapshot();
        let retired = self.db.edit_transaction(|d, tx| {
            let queued = !matches!(removal, BuildRemoval::Manual);
            match removal {
                BuildRemoval::Automatic => {
                    // The caller holds the cross-process storage lock. Recheck mode
                    // and pins before committing, not just when taking a snapshot.
                    if self.storage_mode()? != "delete" {
                        return Ok(false);
                    }
                    // Valid snapshot pins gate retirement. Snapshot-pinned bytes
                    // remain on disk after catalog retirement until a newer
                    // snapshot no longer references them.
                    let _pins = crate::rollback::storage_pins(
                        &self.config().controller.state_dir,
                        crate::BUILD_SHA,
                    )?;
                    if !platform::storage_lifecycle::record_candidates(tx, d, time)?.contains(&key)
                    {
                        return Ok(false);
                    }
                }
                BuildRemoval::Cap => {
                    // Report mode included: this is admission for one app, not
                    // the dry-run cleaner. Pins are enforced when bytes are removed.
                    if !platform::storage_lifecycle::admission_candidates(tx, d, app, time)?
                        .iter()
                        .any(|candidate| candidate == &key)
                    {
                        return Ok(false);
                    }
                }
                BuildRemoval::Manual => {}
            }
            let raw: String =
                tx.query_row("SELECT data FROM native_v1 WHERE id=1", [], |r| r.get(0))?;
            let native: crate::native::Data = serde_json::from_str(&raw)?;
            let image = d
                .server_builds
                .get(&key)
                .and_then(|j| j.artifact.as_ref())
                .map(|artifact| &artifact.image);
            // An image can be explicitly reused by another retained build.
            // Leave it and the owning job intact rather than force-removing it.
            let image_in_use = image.is_some_and(|image| {
                d.builds.iter().any(|(other, b)| {
                    other != &key && b.server.as_ref().is_some_and(|s| &s.image == image)
                }) || state.games.values().any(|i| &i.spec.image == image)
                    || state.published_games.values().any(|s| &s.image == image)
            });
            let protected = d.apps.get(app).is_some_and(|a| a.build == build)
                || d.deployments
                    .values()
                    .any(|dep| dep.app == app && dep.active.build == build)
                || d.pending_promotions
                    .get(app)
                    .is_some_and(|p| p.build == build)
                || d.held_build(app) == Some(build)
                || d.launches
                    .values()
                    .any(|l| l.app == app && l.build == build && l.live(time))
                || native
                    .requests
                    .values()
                    .any(|r| r.app == app && r.build == build && r.expires > time)
                || d.server_builds.get(&key).is_some_and(|j| j.active())
                || state
                    .build_reservation
                    .as_ref()
                    .is_some_and(|r| r.job == key)
                || image_in_use;
            if protected {
                if queued {
                    return Ok(false);
                }
                return Err(fault(
                    409,
                    "build is published, queued, packaging or in use",
                ));
            }
            if queued && !d.builds.contains_key(&key) {
                return Ok(false);
            }
            for l in d
                .launches
                .values_mut()
                .filter(|l| l.app == app && l.build == build)
            {
                l.end(time, platform::LaunchEnd::BuildRemoved);
            }
            tx.execute(
                "INSERT OR IGNORE INTO storage_pending_delete(build_key,automatic) VALUES(?1,?2)",
                rusqlite::params![&key, queued],
            )?;
            d.builds.remove(&key);
            platform::storage_lifecycle::forget(tx, &key)?;
            Ok(true)
        })?;
        if retired {
            self.native_manifests
                .lock()
                .unwrap()
                .retain(|(k, _), _| k != &key);
        }
        Ok(retired)
    }

    fn finish_retired_build(&self, key: &str) -> Result<()> {
        self.finish_retired_files(key, true)
    }

    /// `respect_mode` keeps report and off mode from deleting automatic
    /// tombstones. Cap admission passes false so one unpinned build can be
    /// removed while cleanup is still in report mode. Pins still keep bytes.
    fn finish_retired_files(&self, key: &str, respect_mode: bool) -> Result<()> {
        // Older compatible binaries do not know about the queue. If one recreated
        // this ID during rollback, never delete the new catalog's artifacts.
        if !self.db.catalog()?.builds.contains_key(key) {
            let automatic: bool = match self.db.connection.lock().unwrap().query_row(
                "SELECT automatic FROM storage_pending_delete WHERE build_key=?1",
                [key],
                |r| r.get(0),
            ) {
                Ok(automatic) => automatic,
                Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(()),
                Err(error) => return Err(error.into()),
            };
            if automatic {
                if respect_mode && self.storage_mode()? != "delete" {
                    return Ok(());
                }
                if crate::rollback::storage_pins(
                    &self.config().controller.state_dir,
                    crate::BUILD_SHA,
                )?
                .contains(key)
                {
                    // The logical row is retired, allowing the next snapshot
                    // to stop pinning it. The old snapshot can still restore
                    // it because the artifact and managed job remain intact.
                    return Ok(());
                }
            }
            let path = self.root().join(key);
            match std::fs::remove_dir_all(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            if let Some(parent) = path.parent().filter(|p| p.exists()) {
                std::fs::File::open(parent)?.sync_all()?;
            }
            crate::precompress::remove_stamp(&self.config().controller.state_dir, key)?;
        }
        self.db.connection.lock().unwrap().execute(
            "DELETE FROM storage_pending_delete WHERE build_key=?1",
            [key],
        )?;
        tracing::info!(build = key, "finished durable build cleanup");
        Ok(())
    }

    /// A missing marker disables automatic retirement. A restored older binary
    /// ignores the marker instead of rejecting an unknown configuration key.
    /// Report mode is non-destructive and gives operators a distinct dry-run.
    pub fn cleanup_storage_at(&self, time: u64) -> Result<usize> {
        self.cleanup_storage_excluding(time, None)
    }

    fn storage_mode(&self) -> Result<String> {
        platform::storage_lifecycle::mode(&self.config().controller.state_dir)
    }

    fn cleanup_storage_excluding(&self, time: u64, excluded: Option<&str>) -> Result<usize> {
        let state = &self.config().controller.state_dir;
        // The automatic updater's candidate must not retire files while its
        // database trial is held; a rollback could restore the old catalog.
        match std::fs::symlink_metadata(crate::probation::marker_path(state)) {
            Ok(_) => return Ok(0),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let mode = self.storage_mode()?;
        let _storage_lock = if mode == "off" {
            None
        } else {
            let Some(lock) = crate::rollback::storage_lock(state, false)? else {
                return Ok(0);
            };
            Some(lock)
        };

        // Retry only explicit, durable previous retirements; never scan arbitrary
        // directories, and never remove files for a newly recreated build ID.
        let pending = {
            let c = self.db.connection.lock().unwrap();
            let mut stmt =
                c.prepare("SELECT build_key FROM storage_pending_delete WHERE automatic=0 OR ?1 ORDER BY build_key")?;
            let rows = stmt.query_map([mode == "delete"], |r| r.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for key in pending {
            let Some((app, build)) = key.split_once('/') else {
                continue;
            };
            if !slug(app) || !slug(build) {
                continue;
            }
            let Ok(_app) = self.app_lock(app).try_lock_owned() else {
                continue;
            };
            if let Err(error) = self.finish_retired_build(&key) {
                self.warn_storage_cleanup(&error);
            }
        }
        if mode == "off" {
            return Ok(0);
        }
        let pins = match crate::rollback::storage_pins(state, crate::BUILD_SHA) {
            Ok(pins) => Some(pins),
            Err(error) if mode == "report" => {
                self.warn_storage_cleanup(&error);
                None
            }
            Err(error) => return Err(error),
        };
        let candidates = self.db.edit_transaction(|d, tx| {
            platform::storage_lifecycle::record_candidates(tx, d, time)
        })?;
        if mode == "report" {
            for key in &candidates {
                let snapshot_pinned = pins.as_ref().is_some_and(|p| p.contains(key));
                tracing::info!(build = %key, snapshot_pinned, "storage expiration candidate (report only; final guards still apply)");
            }
            return Ok(0);
        }
        let mut removed = 0;
        for key in candidates {
            if excluded == Some(key.as_str()) {
                continue;
            }
            let Some((app, build)) = key.split_once('/') else {
                continue;
            };
            if !slug(app) || !slug(build) {
                continue;
            }
            let Ok(_app) = self.app_lock(app).try_lock_owned() else {
                continue;
            };
            if self.retire_build(app, build, time, BuildRemoval::Automatic)? {
                removed += 1;
                tracing::info!(build = %key, "expired unused build");
                if let Err(error) = self.finish_retired_build(&key) {
                    self.warn_storage_cleanup(&error);
                }
            }
        }
        Ok(removed)
    }
}

pub(super) async fn remove_build(
    State(p): State<Platform>,
    Path((app, build)): Path<(String, String)>,
    axum::Extension(mutation): axum::Extension<Arc<publication::Mutation>>,
    h: HeaderMap,
) -> Answer {
    p.publisher(&h, Some(&app), "publish")?;
    ensure!(slug(&app) && slug(&build), fault(400, "invalid ID"));
    tokio::task::spawn_blocking(move || -> Result<()> {
        let _mutation = mutation;
        let _storage_lock = if p.storage_enabled() {
            let Some(lock) =
                crate::rollback::storage_lock(&p.config().controller.state_dir, false)?
            else {
                return Err(fault(
                    503,
                    "storage snapshot or cleanup is busy; retry removal shortly",
                ));
            };
            Some(lock)
        } else {
            None
        };
        p.retire_build(&app, &build, now(), BuildRemoval::Manual)?;
        p.finish_retired_build(&build_key(&app, &build))
    })
    .await
    .map_err(anyhow::Error::from)??;
    Ok(reply(json!({"ok":true})))
}

#[cfg(test)]
mod storage_tests {
    use super::*;
    #[test]
    fn reservation_release_is_bounded_and_concurrent() {
        let total = Arc::new(Mutex::new(30));
        let mut first = UploadReservation {
            total: total.clone(),
            remaining: 10,
        };
        let second = UploadReservation {
            total: total.clone(),
            remaining: 20,
        };
        first.written(4);
        assert_eq!(*total.lock().unwrap(), 26);
        std::thread::spawn(move || drop(second)).join().unwrap();
        assert_eq!(*total.lock().unwrap(), 6);
        first.written(30);
        drop(first);
        assert_eq!(*total.lock().unwrap(), 0);
    }

    #[test]
    fn reservation_acquire_rejects_507_without_leaking_capacity() {
        let total = Arc::new(Mutex::new(20));
        let error =
            match UploadReservation::acquire_with_available(total.clone(), 100, 30, true, || {
                Ok(149)
            }) {
                Ok(_) => panic!("accepted a reservation below the reserve floor"),
                Err(error) => error,
            };
        assert_eq!(error.downcast_ref::<Fault>().unwrap().status, 507);
        assert_eq!(*total.lock().unwrap(), 20);
        let reservation =
            UploadReservation::acquire_with_available(total.clone(), 100, 30, true, || Ok(150))
                .unwrap();
        assert_eq!(*total.lock().unwrap(), 50);
        drop(reservation);
        assert_eq!(*total.lock().unwrap(), 20);
    }

    #[test]
    fn pressure_throttle_claims_at_most_once_per_window() {
        let clock = std::sync::atomic::AtomicU64::new(0);
        assert!(claim_interval(&clock, 100, 10));
        assert!(!claim_interval(&clock, 100, 10));
        assert!(!claim_interval(&clock, 109, 10));
        assert!(claim_interval(&clock, 110, 10));
    }

    #[test]
    fn declared_length_cannot_trickle_past_bytes_received() {
        use std::time::Duration;
        let floor = Duration::from_secs(limits::REQUEST_SECONDS);
        let max = limits::FILE_BYTES;
        // A declared maximum still dies once 240s have passed and almost no bytes arrived.
        assert!(
            next_upload_wait(
                floor + Duration::from_secs(1),
                Duration::from_secs(1),
                1,
                max
            )
            .is_err()
        );
        // The same instant is fine while the bytes received justify the pace.
        assert!(
            next_upload_wait(
                floor + Duration::from_secs(1),
                Duration::from_secs(1),
                4_000_000,
                max
            )
            .is_ok()
        );
        // The declared size remains an overall cap, including for a tiny file.
        assert!(next_upload_wait(floor, Duration::from_secs(1), 16, 16).is_err());
        let cap = limits::upload_budget_seconds(max);
        assert!(
            next_upload_wait(Duration::from_secs(cap), Duration::from_secs(1), max, max).is_err()
        );
        let on_pace = next_upload_wait(
            Duration::from_secs(1_000),
            Duration::from_secs(1),
            32_000 * 1_000,
            max,
        )
        .unwrap();
        assert_eq!(on_pace, Duration::from_secs(120) + Duration::from_millis(1));
        // The first 240 seconds are not a rate failure, and silence still is.
        assert!(next_upload_wait(floor, Duration::from_secs(1), 1, max).is_ok());
        assert!(
            next_upload_wait(
                Duration::from_secs(30),
                Duration::from_secs(limits::UPLOAD_IDLE_SECONDS),
                50_000_000,
                max
            )
            .is_err()
        );
    }

    #[test]
    fn content_length_over_the_cap_is_rejected_before_any_body() {
        let over_header = capped_content_length(Some(limits::FILE_BYTES + 1), limits::FILE_BYTES);
        assert_eq!(
            over_header
                .unwrap_err()
                .downcast_ref::<Fault>()
                .unwrap()
                .status,
            413
        );
        assert_eq!(
            capped_content_length(Some(16), limits::FILE_BYTES).unwrap(),
            Some(16)
        );
        assert_eq!(
            capped_content_length(None, limits::FILE_BYTES).unwrap(),
            None
        );
        let mut headers = HeaderMap::new();
        assert_eq!(content_length_header(&headers).unwrap(), None);
        headers.insert(header::CONTENT_LENGTH, " 16 ".parse().unwrap());
        assert_eq!(content_length_header(&headers).unwrap(), Some(16));
        headers.insert(header::CONTENT_LENGTH, "nope".parse().unwrap());
        assert_eq!(
            content_length_header(&headers)
                .unwrap_err()
                .downcast_ref::<Fault>()
                .unwrap()
                .status,
            400
        );
    }
}
