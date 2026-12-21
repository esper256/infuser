//! The base is selected by the operator. Publisher input is data only.
use super::*;
use executable::{Inventory, VERSION};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

/// Constructed only after the local engine has actually enforced the limits.
pub struct ExecutableWorker {
    docker: DockerWorker,
    base: String,
    pub(crate) target: executable::Target,
}
impl ExecutableWorker {
    pub async fn open(settings: ControllerSettings, base: &str) -> Result<Self> {
        let target = executable::Target::host()?;
        ensure!(
            local_image_id(base),
            "pin the executable base by its local sha256 image ID"
        );
        let docker = DockerWorker { settings };
        let image = docker
            .inspect("image", base)
            .await
            .context("stage the pinned executable base first")?;
        let config = &image["Config"];
        ensure!(
            image["Id"] == base
                && image["Architecture"] == target.docker_arch
                && image["Os"] == "linux"
                && config["Labels"]["org.infuser.base.executable"] == "1"
                && config["Labels"]["org.infuser.base.session-pipes"] == "1"
                && config["Entrypoint"] == json!(["/infuser-guard"])
                && config["Healthcheck"]["Test"] == json!(["CMD", "/infuser-guard", "probe"])
                && config["User"] == "1000:1000"
                && config["Volumes"].is_null()
                && config["Labels"][EXECUTABLE_LABEL].is_null(),
            "incompatible executable base for {}",
            target.platform
        );
        docker.run(&["run","--pull=never","--rm","--read-only","--network","none",
            "--cap-drop","ALL","--security-opt","no-new-privileges:true",
            "--pids-limit","128","--memory","64m","--memory-swap","64m","--cpus","0.250",base,"check"],30)
            .await.context("executable isolation check failed; verify cgroup v2 CPU, memory, swap and PID enforcement")?;
        docker.check_space().await?;
        Ok(Self {
            docker,
            base: base.into(),
            target,
        })
    }
    pub fn base(&self) -> &str {
        &self.base
    }

    pub async fn build(
        &self,
        owner: &str,
        key: &str,
        job: &Job,
        source: &Path,
        progress: Progress,
    ) -> Result<Artifact> {
        let result = tokio::time::timeout(
            BUILD_TIMEOUT,
            self.assemble(owner, key, job, source, &progress),
        )
        .await
        .context("executable packaging deadline exceeded")
        .and_then(|r| r);
        self.docker.cleanup(owner, key, result.is_err()).await?;
        result
    }

    async fn assemble(
        &self,
        owner: &str,
        key: &str,
        job: &Job,
        source: &Path,
        progress: &Progress,
    ) -> Result<Artifact> {
        let docker = &self.docker;
        let recipe = &job.recipe;
        self.target.check_recipe(recipe)?;
        let config = Config {
            controller: docker.settings.clone(),
            games: Default::default(),
            sites: Default::default(),
        };
        recipe.validate_limits(&config)?;
        let seal = job.seal.as_ref().context("unsealed executable job")?;
        ensure!(
            seal.base_image == self.base && seal.recipe_version == VERSION,
            "restore the exact sealed executable base and recipe"
        );
        docker.check_space().await?;
        let work = docker.settings.state_dir.join("packaging-work");
        let source = source.to_owned();
        let frozen = job.clone();
        let staging = tokio::task::spawn_blocking(move || stage(&work, &source, &frozen)).await??;
        let hash = digest(key.as_bytes());
        let name = format!("infuser-package-{owner}-{}", &hash[..16]);
        let tag = format!("infuser-package-{owner}:{}", &hash[..20]);
        let owner_label = format!("{OWNER}={owner}");
        let job_label = format!("{JOB}={key}");
        progress(
            Phase::Packaging,
            "Assembling the verified executable image.",
        )?;
        // No RUN, build context, host mount or shell. Only the trusted guard
        // and the declared absolute entry can become the container command.
        docker
            .run(
                &[
                    "create",
                    "--pull=never",
                    "--network",
                    "none",
                    "--name",
                    &name,
                    "--user",
                    "1000:1000",
                    "--workdir",
                    "/app",
                    "--entrypoint",
                    "/infuser-guard",
                    "--label",
                    &owner_label,
                    "--label",
                    &job_label,
                    "--label",
                    &format!("{EXECUTABLE_LABEL}=1"),
                    "--env",
                    "PORT=8080",
                    "--env",
                    "INFUSER_PORT=8080",
                    "--env",
                    &format!("INFUSER_HEALTH_PATH={}", recipe.health_path),
                    "--env",
                    &format!("INFUSER_MEMORY_MB={}", recipe.memory_mb),
                    "--env",
                    &format!("INFUSER_CPU_MILLIS={}", recipe.cpu_millis),
                    "--health-start-interval",
                    "1s",
                    "--health-start-period",
                    &format!("{}s", recipe.startup_seconds),
                    &self.base,
                    &format!("/app/{}", recipe.entry),
                ],
                30,
            )
            .await?;
        let context =
            tempfile::NamedTempFile::new_in(docker.settings.state_dir.join("packaging-work"))?;
        // Generate this tar ourselves. docker cp from a directory can retain
        // the service UID, which may match the runtime user.
        let status = Command::new("tar")
            .process_group(0)
            .env_remove("TAR_OPTIONS")
            .kill_on_drop(true)
            .args([
                "--create",
                "--numeric-owner",
                "--owner=0",
                "--group=0",
                "--mode=ugo-w",
                "-C",
            ])
            .arg(staging.path())
            .arg(".")
            .stdout(Stdio::from(context.reopen()?))
            .status()
            .await?;
        ensure!(status.success(), "failed to prepare executable files");
        docker
            .run_input(
                &["cp", "-", &format!("{name}:/app/")],
                60,
                Some(context.path()),
            )
            .await?;
        let committed = docker.run(&["commit", &name, &tag], 120).await?;
        let id = committed.trim();
        ensure!(local_image_id(id), "missing packaged image ID");
        let built = docker.inspect("image", id).await?;
        ensure!(
            built["Id"] == id
                && built["Config"]["Entrypoint"] == json!(["/infuser-guard"])
                && built["Config"]["User"] == "1000:1000"
                && built["Config"]["Volumes"].is_null()
                && built["Config"]["Labels"][EXECUTABLE_LABEL] == "1"
                && built["Config"]["Cmd"] == json!([format!("/app/{}", recipe.entry)])
                && built["Config"]["Healthcheck"]["Test"]
                    == json!(["CMD", "/infuser-guard", "probe"]),
            "packaged image lost its isolation contract"
        );
        docker
            .readiness(&name, (&owner_label, &job_label), recipe, id, progress)
            .await?;
        Ok(Artifact {
            image: id.into(),
            image_bytes: built["Size"].as_u64().context("image size missing")?,
            base_image: self.base.clone(),
            lock_sha256: String::new(),
            recipe_version: VERSION,
        })
    }
}

fn stage(work: &Path, source: &Path, job: &Job) -> Result<tempfile::TempDir> {
    let seal = job.seal.as_ref().context("unsealed server")?;
    let files = Inventory::scan(&job.recipe, source)?;
    ensure!(
        files.sizes == job.files && files.sha256 == seal.sha256,
        "server files differ from sealed inputs"
    );
    fs::create_dir_all(work)?;
    let tmp = tempfile::tempdir_in(work)?;
    for name in files.sizes.keys() {
        let dest = tmp.path().join(name);
        let parent = dest.parent().unwrap();
        fs::create_dir_all(parent)?;
        for dir in parent.ancestors().take_while(|d| d.starts_with(tmp.path())) {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o755))?;
        }
        fs::copy(source.join(name), &dest)?;
        let mode = if *name == job.recipe.entry {
            0o555
        } else {
            0o444
        };
        fs::set_permissions(dest, fs::Permissions::from_mode(mode))?;
    }
    // Re-scan the private copy so a source change cannot reach docker cp.
    files.verify(tmp.path(), &job.recipe)?;
    Ok(tmp)
}
