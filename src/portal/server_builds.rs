use super::*;
use crate::publish_limits as limits;
use crate::server_package::{
    self as package, Phase, executable,
    worker::{Engine, Progress},
};
use anyhow::Context;

pub(super) fn capabilities(p: &Platform) -> Value {
    let mut recipes = vec![];
    if let Some(settings) = &p.config().controller.node_packaging {
        recipes.push(json!({"runtime":"node","node_majors":settings.images.keys().filter_map(|v| v.parse::<u16>().ok()).collect::<Vec<_>>(),"lockfile_versions":[2,3],"install_scripts":false,"entry_extensions":["js","mjs","cjs"],"port":8080}));
    }
    if let Some(worker) = &p.executable {
        recipes.push(worker.target.capability());
    }
    if recipes.is_empty() {
        return json!({"version":1,"enabled":false});
    }
    json!({"version":1,"enabled":true,"recipes":recipes,"max_source_bytes":package::SOURCE_BYTES,"max_file_bytes":package::SOURCE_FILE_BYTES,"max_files":limits::FILE_COUNT})
}
pub(super) fn content_bytes(data: &platform::Data) -> u64 {
    data.sdk_art_bytes
        + data
            .builds
            .values()
            .flat_map(|b| b.files.values())
            .sum::<u64>()
        + data
            .server_builds
            .values()
            .flat_map(|j| j.files.values())
            .sum::<u64>()
        + data
            .metadata
            .values()
            .map(|m| m.card_art_bytes)
            .sum::<u64>()
}
impl Platform {
    // Invoked only after runtime integration has been verified. Config alone
    // cannot advertise a recipe whose image or resource limits are missing.
    pub async fn enable_executable_worker(&mut self) -> Result<()> {
        let settings = &self.config().controller;
        let base = &settings
            .executable_packaging
            .as_ref()
            .context("executable packaging disabled")?
            .base_image;
        let worker = package::worker::ExecutableWorker::open(settings.clone(), base).await?;
        self.executable = Some(Arc::new(worker));
        Ok(())
    }
    pub(super) fn executable_base(&self) -> Option<&str> {
        self.executable.as_ref().map(|w| w.base())
    }
    pub(crate) fn recipe_blocked(&self, job: &package::Job) -> bool {
        job.blocked(self.config(), self.executable_base())
    }
    pub(super) fn server_file_limit(&self, app: &str, values: &BTreeMap<String, String>) -> u64 {
        let limit = || {
            let build = values.get("build")?;
            let path = values.get("path")?;
            if !slug(app) || !slug(build) || !executable::valid_path(path) {
                return None;
            }
            let data = self.db.catalog().ok()?;
            let job = data.server_builds.get(&build_key(app, build))?;
            (job.state == Phase::Uploading && job.matches_base(self.executable_base()))
                .then(|| executable::file_limit(&job.recipe, path))
        };
        limit().unwrap_or(package::SOURCE_FILE_BYTES as u64)
    }
    fn server_source(&self, key: &str) -> PathBuf {
        self.config()
            .controller
            .state_dir
            .join("server-sources")
            .join(key)
    }
    /// Allows an alternate constrained worker, including the fake worker used by
    /// the fast publication journey. Production uses the Docker recipe worker.
    pub fn with_packager(mut self, engine: Arc<dyn Engine>) -> Self {
        self.packager = engine;
        self
    }

    // Only during Platform::open. Runtime worker recovery can overlap PUTs.
    pub(super) fn recover_uploads(&self) -> Result<()> {
        let data = self.db.catalog()?;
        // The upload rename is durable before its catalog transaction. Never
        // adopt unaccounted bytes after a crash. An interrupted replacement
        // must be uploaded again if its recorded hash or size differs.
        for (key, job) in &data.server_builds {
            if job.state == Phase::Uploading && job.recipe.runtime == "executable" {
                anyhow::ensure!(
                    key.split_once('/')
                        .is_some_and(|(app, build)| slug(app) && slug(build)),
                    "invalid server upload key"
                );
                let root = self.server_source(key);
                if root.try_exists()? {
                    anyhow::ensure!(
                        root.symlink_metadata()?.is_dir()
                            && root.parent().unwrap().symlink_metadata()?.is_dir(),
                        "invalid server upload directory"
                    );
                    reconcile_upload(&root, &root, job)?;
                }
            }
        }
        Ok(())
    }
    pub async fn recover_packaging(&self) -> Result<()> {
        let state = self.controller.snapshot();
        let data = self.db.read()?;
        let mut interrupted: Vec<String> = data
            .server_builds
            .iter()
            .filter(|(_, j)| matches!(j.state, Phase::Packaging | Phase::Checking))
            .map(|(k, _)| k.clone())
            .collect();
        if let Some(r) = &state.build_reservation
            && !interrupted.contains(&r.job)
        {
            interrupted.push(r.job.clone());
        }
        for key in interrupted {
            let preserve = data
                .server_builds
                .get(&key)
                .is_some_and(|j| j.state == Phase::Ready);
            self.packager.cleanup(&state.owner, &key, !preserve).await?;
            self.db.edit_transaction(|d, tx| {
                if let Some(job) = d.server_builds.get_mut(&key) && matches!(job.state,Phase::Packaging|Phase::Checking) {
                        job.state = Phase::Failed;
                        job.error = Some("packaging_interrupted".into());
                        job.log("The controller restarted during packaging. Retry this sealed build or upload a new build.");
                        platform::storage_lifecycle::touch(tx, &key, now())?;
                }
                Ok(())
            })?;
            if state
                .build_reservation
                .as_ref()
                .is_some_and(|r| r.job == key)
            {
                self.controller.release_build(&key)?;
            }
        }
        // Staging is private and disposable. A killed daemon cannot run tempfile
        // destructors; remove leftovers only after its owned workers are gone.
        let staging = self.config().controller.state_dir.join("packaging-work");
        if staging.exists() {
            std::fs::remove_dir_all(staging)?;
        }
        Ok(())
    }
    /// Process at most one durable job. Do not run concurrently with itself.
    pub async fn packaging_step(&self) -> Result<()> {
        let Ok(_work) = self.controller.maintenance.enter() else {
            return Ok(());
        };
        if self.controller.snapshot().build_reservation.is_some() {
            self.recover_packaging().await?;
        }
        let state = self.controller.snapshot();
        let owner = state.owner.clone();
        let data = self.db.read()?;
        for (key, job) in &data.server_builds {
            if !data.builds.contains_key(key) && !job.active() {
                let deferred: bool = self.db.connection.lock().unwrap().query_row(
                    "SELECT EXISTS(SELECT 1 FROM storage_pending_delete WHERE build_key=?1)",
                    [key],
                    |r| r.get(0),
                )?;
                if deferred {
                    // The physical retirement queue also protects the paired
                    // source and image while a retained snapshot needs them.
                    continue;
                }
                // Only remove a managed image whose owning build and every
                // retained reference are gone. New publishers cannot adopt an
                // image while its durable orphan job is being retired.
                if let Some(artifact) = &job.artifact
                    && (data
                        .builds
                        .values()
                        .any(|b| b.server.as_ref().is_some_and(|s| s.image == artifact.image))
                        || state.games.values().any(|i| i.spec.image == artifact.image)
                        || state
                            .published_games
                            .values()
                            .any(|s| s.image == artifact.image))
                {
                    continue;
                }
                self.packager.cleanup(&owner, key, true).await?;
                let source = self.server_source(key);
                if source.exists() {
                    std::fs::remove_dir_all(source)?;
                }
                self.db.edit(|d| {
                    d.server_builds.remove(key);
                    Ok(())
                })?;
                return Ok(());
            }
        }

        let Some((key, job)) = data
            .server_builds
            .iter()
            .find(|(_, j)| j.state == Phase::Queued && !self.recipe_blocked(j))
            .map(|(k, j)| (k.clone(), j.clone()))
        else {
            return Ok(());
        };
        if !self.controller.reserve_build(
            &key,
            package::BUILD_MEMORY_MB,
            package::BUILD_CPU_MILLIS,
        )? {
            return Ok(());
        }
        self.db.edit_transaction(|d, tx| {
            let job = d
                .server_builds
                .get_mut(&key)
                .ok_or_else(|| fault(404, "server build disappeared"))?;
            job.state = Phase::Packaging;
            job.attempt += 1;
            job.started = now();
            job.error = None;
            job.log("Packaging started.");
            platform::storage_lifecycle::touch(tx, &key, now())?;
            Ok(())
        })?;
        tracing::info!(job = %key, attempt = job.attempt + 1, "Server packaging started");
        let db = self.db.clone();
        let progress_key = key.clone();
        let progress: Progress = Arc::new(move |state, line| {
            db.edit_transaction(|d, tx| {
                let job = d
                    .server_builds
                    .get_mut(&progress_key)
                    .ok_or_else(|| fault(404, "server build disappeared"))?;
                job.state = state;
                job.log(line);
                platform::storage_lifecycle::touch(tx, &progress_key, now())?;
                Ok(())
            })
        });
        let mut result = if job.recipe.runtime == "executable" {
            self.executable
                .as_ref()
                .context("executable worker unavailable")?
                .build(&owner, &key, &job, &self.server_source(&key), progress)
                .await.map_err(|_| fault(422, "Executable packaging failed. Check the sealed inputs, PORT and HTTP 200 readiness endpoint."))
        } else {
            self.packager
                .build(
                    &owner,
                    &key,
                    &job.recipe,
                    &self.server_source(&key),
                    progress,
                )
                .await
        };
        if let Ok(artifact) = &result {
            let used = self
                .db
                .read()?
                .server_builds
                .iter()
                .filter(|(k, _)| *k != &key)
                .filter_map(|(_, j)| j.artifact.as_ref())
                .map(|a| a.image_bytes)
                .sum::<u64>();
            if used.saturating_add(artifact.image_bytes)
                > package::budget(&self.config().controller) * limits::MIB
            {
                result = Err(fault(
                    507,
                    "server image budget is full; remove an unused build before retrying",
                ));
            }
        }
        // Even an engine failure must prove cleanup before releasing capacity.
        self.packager.cleanup(&owner, &key, result.is_err()).await?;
        self.db.edit_transaction(|d, tx| {
            let job = d.server_builds.get_mut(&key).ok_or_else(|| fault(404,"server build disappeared"))?;
            match result {
                Ok(artifact) => {
                    tracing::info!(job = %key, image = %artifact.image, "Server packaging ready");
                    d.builds.get_mut(&key).ok_or_else(|| fault(404,"build disappeared"))?.server = Some(job.recipe.game(artifact.image.clone()));
                    job.artifact = Some(artifact); job.state = Phase::Ready; job.error = None;
                    job.log("Server image passed readiness checks. The paired build is ready to publish.");
                }
                Err(error) => {
                    // Detailed output remains in the app-scoped job log.
                    tracing::warn!(job = %key, "Server packaging failed; inspect publisher job logs");
                    job.state = Phase::Failed; job.artifact = None; job.error = Some("packaging_failed".into());
                    job.log(&format!("{error:#}"));
                }
            }
            platform::storage_lifecycle::touch(tx, &key, now())?;
            Ok(())
        })?;
        self.controller.release_build(&key)?;
        Ok(())
    }
}

fn job_status(job: &package::Job, p: &Platform) -> Response {
    let mut result = json!(job);
    if p.recipe_blocked(job) {
        result["blocked"] = json!("The sealed server recipe is unavailable on this host.");
    }
    reply(result)
}
pub(super) async fn status(
    State(p): State<Platform>,
    Path((app, build)): Path<(String, String)>,
    h: HeaderMap,
) -> Answer {
    p.publisher(&h, Some(&app), "publish")?;
    let data = p.db.catalog()?;
    let job = data
        .server_builds
        .get(&build_key(&app, &build))
        .ok_or_else(|| fault(404, "build has no managed server recipe"))?;
    Ok(job_status(job, &p))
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
        slug(&app) && slug(&build) && package::source_path(&path),
        fault(
            400,
            "invalid server source path; hidden files, node_modules and credentials are excluded"
        )
    );
    tokio::task::spawn_blocking(move || -> Answer {
        let _mutation = mutation;
        let key = build_key(&app, &build);
        let target = p.server_source(&key).join(&path);
        let _guard = p.publishing.lock().unwrap();
        let data = p.db.catalog()?;
        let job = data
            .server_builds
            .get(&key)
            .ok_or_else(|| fault(404, "create a build with server_recipe first"))?;
        ensure!(
            job.state == Phase::Uploading && data.builds.get(&key).is_some_and(|b| !b.ready),
            fault(
                409,
                "server build inputs are sealed; upload a new build to change them"
            )
        );
        validate_upload(&p, job, &path,staged.bytes)?;
        let prior = job.files.get(&path).copied().unwrap_or(0);
        let size = staged.bytes;
        ensure!(
            job.files.len() < limits::FILE_COUNT || job.files.contains_key(&path),
            fault(413, "too many server source files")
        );
        ensure!(
            job.files.values().sum::<u64>() - prior + size <= package::SOURCE_BYTES,
            fault(
                413,
                &format!(
                    "server source exceeds {} MiB",
                    package::SOURCE_BYTES / limits::MIB
                )
            )
        );
        ensure!(
            content_bytes(&data) - prior + size
                <= p.config().controller.content_budget_mb * 1024 * 1024,
            fault(507, "installation content budget is full; remove an unused build or wait for eligible storage cleanup")
        );
        p.ensure_publish_disk(size.saturating_mul(2))?;
        std::fs::create_dir_all(target.parent().unwrap())?;
        // Keep the original inode until the catalog transaction commits.
        let backup = if job.recipe.runtime=="executable" && target.try_exists()? {
            let temp=tempfile::tempdir_in(staged.file.path().parent().unwrap())?;
            std::fs::hard_link(&target,temp.path().join("prior"))?;
            Some(temp)
        } else {None};
        std::fs::rename(staged.file.path(), &target)?;
        let record=|| -> Result<()> {
            std::fs::File::open(target.parent().unwrap())?.sync_all()?;
            p.db.record_server_build_file(&key,path.clone(),size,&staged.sha256)
        };
        if let Err(error)=record() {
            if let Some(temp)=backup {
                std::fs::rename(temp.path().join("prior"),target)?;
            } else if job.recipe.runtime=="executable" {
                std::fs::remove_file(target)?;
            }
            return Err(error.into());
        }
        Ok(reply(json!({"path":path,"bytes":size})))
    })
    .await
    .map_err(|e| fault(500, &format!("upload worker failed: {e}")))?
}
pub(super) async fn start(
    State(p): State<Platform>,
    Path((app, build)): Path<(String, String)>,
    h: HeaderMap,
    axum::Extension(mutation): axum::Extension<Arc<publication::Mutation>>,
) -> Answer {
    p.publisher(&h, Some(&app), "publish")?;
    tokio::task::spawn_blocking(move || -> Answer {
        let _mutation = mutation;
        let key = build_key(&app, &build);
        let data = p.db.catalog()?;
        let job = data
            .server_builds
            .get(&key)
            .ok_or_else(|| fault(404, "build has no managed server recipe"))?;
        ensure!(
            data.builds.contains_key(&key),
            fault(404, "build was removed")
        );
        if matches!(job.state, Phase::Uploading | Phase::Failed) {
            validate_inputs(&p, &key, job)?;
            ensure!(
                data.builds[&key].files.contains_key("index.html"),
                fault(
                    422,
                    "upload the client export before finalizing its paired server"
                )
            );
            let _guard = p.publishing.lock().unwrap();
            p.db.edit_transaction(|d, tx| {
                let job = d.server_builds.get_mut(&key).unwrap();
                job.state = Phase::Queued;
                job.error = None;
                job.logs.clear();
                job.log("Queued; packaging starts when host capacity is available.");
                platform::storage_lifecycle::touch(tx, &key, now())?;
                Ok(())
            })?;
        }
        let updated = p.db.catalog()?;
        let job = &updated.server_builds[&key];
        let mut response = job_status(job, &p);
        if job.state != Phase::Ready {
            *response.status_mut() = StatusCode::ACCEPTED;
        }
        Ok(response)
    })
    .await
    .map_err(|e| fault(500, &format!("packaging preparation failed: {e}")))?
}

fn reconcile_upload(
    root: &std::path::Path,
    dir: &std::path::Path,
    job: &package::Job,
) -> Result<()> {
    for file in std::fs::read_dir(dir)? {
        let file = file?;
        let path = file.path();
        let kind = file.file_type()?;
        if kind.is_dir() {
            reconcile_upload(root, &path, job)?;
            if std::fs::read_dir(&path)?.next().is_none() {
                std::fs::remove_dir(&path)?;
            }
        } else {
            let name = path
                .strip_prefix(root)?
                .to_str()
                .context("invalid server upload name")?;
            if !kind.is_file() || job.files.get(name).copied() != Some(file.metadata()?.len()) {
                std::fs::remove_file(path)?;
            }
        }
    }
    Ok(())
}

fn validate_inputs(p: &Platform, key: &str, job: &package::Job) -> Result<()> {
    let source = p.server_source(key);
    if job.recipe.runtime == "executable" {
        ensure!(
            job.matches_base(p.executable_base()),
            fault(422, "restore the pinned executable base before retrying")
        );
        let inventory = executable::Inventory::scan(&job.recipe, &source)
            .map_err(|e| fault(422, &e.to_string()))?;
        ensure!(
            inventory.sizes == job.files
                && job
                    .seal
                    .as_ref()
                    .is_some_and(|seal| inventory.sha256 == seal.sha256),
            fault(
                422,
                "server files differ from uploaded inputs; upload the original files again or start a new build"
            )
        );
    } else {
        ensure!(
            job.seal.is_none(),
            fault(422, "sealed recipe needs a compatible worker")
        );
        job.recipe
            .validate(p.config())
            .map_err(|e| fault(422, &e.to_string()))?;
        ensure!(
            job.files.contains_key(&job.recipe.entry)
                && job.files.contains_key("package.json")
                && job.files.contains_key("package-lock.json"),
            fault(
                422,
                "upload the entry file, package.json and package-lock.json before finalizing"
            )
        );
        package::dependencies(
            &std::fs::read(source.join("package.json"))?,
            &std::fs::read(source.join("package-lock.json"))?,
        )
        .map_err(|e| fault(422, &e.to_string()))?;
    }
    Ok(())
}

fn validate_upload(p: &Platform, job: &package::Job, path: &str, size: u64) -> Result<()> {
    if job.recipe.runtime == "executable" {
        ensure!(
            job.matches_base(p.executable_base()),
            fault(422, "restore the pinned executable base")
        );
        ensure!(
            executable::valid_path(path),
            fault(400, "invalid executable bundle path")
        );
        ensure!(
            !executable::conflicts(&job.recipe.entry, path)
                && !job.files.keys().any(|old| executable::conflicts(old, path)),
            fault(409, "ambiguous executable bundle path")
        );
    } else {
        ensure!(
            job.seal.is_none() && job.recipe.node_version().is_ok(),
            fault(422, "server upload needs a compatible worker")
        );
    }
    let limit = executable::file_limit(&job.recipe, path);
    ensure!(
        size <= limit,
        fault(
            413,
            &format!("server source file exceeds {} MiB", limit / limits::MIB)
        )
    );
    Ok(())
}
