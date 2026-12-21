//! One disposable sealed image, including the production readiness check.
use super::*;
use crate::server_package::{
    Job, Recipe, Seal,
    worker::{DockerWorker, Engine, ExecutableWorker},
};
use std::io::{self, Write};
use tokio::signal::unix::{SignalKind, signal};
const JOB: &str = "sandbox/local";

pub(super) struct Image {
    pub spec: crate::config::Game,
    worker: DockerWorker,
    owner: String,
    signals: tokio::task::JoinHandle<()>,
}

impl Image {
    pub async fn prepare(
        cfg: &Config,
        project: &Path,
        settings: &Value,
        files: &BTreeMap<String, u64>,
    ) -> Result<Self> {
        let base = std::env::var("INFUSER_EXECUTABLE_BASE").context(
            "Stage the trusted base and set INFUSER_EXECUTABLE_BASE to its local sha256 image ID. See docs/sdk/sandbox.md",
        )?;
        let mut server = settings["server"].clone();
        let dir = server
            .as_object_mut()
            .and_then(|s| s.remove("dir"))
            .context("Missing server.dir")?;
        let recipe: Recipe = serde_json::from_value(server)?;
        executable::Target::host()?.check_recipe(&recipe)?;
        recipe.validate_limits(cfg)?;
        let source = executable::root(
            project,
            Path::new(dir.as_str().context("Invalid server.dir")?),
        )?;
        ensure!(
            project_engine(project) != "vite" || !source.starts_with(project.join("public")),
            "keep server.dir outside Vite public/"
        );
        let bundle = executable::Inventory::scan(&recipe, &source)?;
        let dest = cfg.controller.state_dir.join("content").join(JOB);
        let staged = files
            .keys()
            .map(|name| (name.clone(), dest.join(name)))
            .collect::<Vec<_>>();
        bundle.public_hashes(&source, &staged)?;
        let mut job = Job::new(recipe);
        job.files = bundle.sizes;
        job.seal = Some(Seal {
            base_image: base.clone(),
            recipe_version: executable::VERSION,
            sha256: bundle.sha256,
        });
        // Register before the first Docker operation. A signal during assembly
        // waits for that bounded operation and cleanup, including an in-flight commit.
        let mut interrupt = signal(SignalKind::interrupt())?;
        let mut terminate = signal(SignalKind::terminate())?;
        let signals = tokio::spawn(async move {
            tokio::select! {_=interrupt.recv()=>{},_=terminate.recv()=>{}}
        });
        let worker = ExecutableWorker::open(cfg.controller.clone(), &base).await?;
        let owner = secret();
        let progress = Arc::new(|_, line: &str| {
            let _ = writeln!(io::stderr().lock(), "{line}");
            Ok(())
        });
        let docker = DockerWorker {
            settings: cfg.controller.clone(),
        };
        let built = match worker.build(&owner, JOB, &job, &source, progress).await {
            Ok(built) => built,
            Err(err) => {
                docker
                    .cleanup(&owner, JOB, true)
                    .await
                    .context("Could not remove the interrupted sandbox build")?;
                return Err(err);
            }
        };
        Ok(Self {
            spec: job.recipe.game(built.image),
            owner,
            signals,
            worker: docker,
        })
    }

    pub async fn serve(
        &self,
        p: Platform,
        listener: TcpListener,
        router: Router,
        url: &str,
    ) -> Result<()> {
        if self.signals.is_finished() {
            return Ok(());
        }
        writeln!(io::stdout().lock(), "{}", json!({"url":url}))?;
        let _ = writeln!(
            io::stderr().lock(),
            "Open the URL above. Ctrl+C removes this sandbox and its game image."
        );
        let mut web = tokio::spawn(async move { axum::serve(listener, router).await });
        let mut links = portal::SessionLinks::default();
        let mut tick = tokio::time::interval(std::time::Duration::from_millis(500));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let result = loop {
            tokio::select! {
                result=&mut web=>break result?.map_err(anyhow::Error::from),
                _=tick.tick()=> {
                    if self.signals.is_finished() {break Ok(());}
                    if let Err(error)=p.controller.reconcile(now()).await {break Err(error);}
                    links.sync(&p);
                }
            }
        };
        web.abort();
        p.controller.stop(APP)?;
        p.controller.reconcile(now()).await?;
        result
    }

    pub async fn cleanup(self) -> Result<()> {
        // The runtime inherits the unique owner and job labels. This also
        // removes a partially started runtime after a reconcile error.
        self.worker
            .cleanup(&self.owner, JOB, true)
            .await
            .context("Could not remove disposable sandbox containers and image")
    }
}
