use anyhow::{Context, Result, ensure};
use infuser::{
    config::Config,
    server_package::{
        Job, Seal,
        executable::{Inventory, VERSION},
        worker::{DockerWorker, Engine, ExecutableWorker, Progress},
    },
};
use serde_json::json;
use std::{fs, sync::Arc};

#[tokio::test]
#[ignore = "requires a staged Infuser base and a disposable Docker engine"]
async fn sealed_image_readiness() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\ndisk_reserve_mb=64",
        temp.path()
    ))?;
    let base = std::env::var("INFUSER_TEST_EXECUTABLE_BASE")?;
    let candidate = ExecutableWorker::open(cfg.controller.clone(), &base).await;
    if std::env::var_os("INFUSER_EXPECT_UNCONFINED").is_some() {
        let error = candidate
            .err()
            .context("expected unsupported engine refusal")?;
        ensure!(
            error
                .to_string()
                .contains("executable isolation check failed"),
            "{error:#}"
        );
        return Ok(());
    }
    let worker = candidate?;
    let owner = infuser::store::secret();
    let key = "portable/one";
    let dir = temp.path().join("source");
    fs::create_dir_all(dir.join("bin"))?;
    fs::copy(
        std::env::var("INFUSER_TEST_STATIC_SERVER")?,
        dir.join("bin/duel"),
    )?;
    fs::write(dir.join("catalog"), b"rules")?;
    let mut job = Job::new(serde_json::from_value(json!({
        "runtime":"executable","platform":"linux-x86_64","entry":"bin/duel",
        "startup_seconds":4,"health_path":"/ready",
    }))?);
    let inventory = Inventory::scan(&job.recipe, &dir)?;
    job.files = inventory.sizes;
    job.seal = Some(Seal {
        base_image: base.clone(),
        recipe_version: VERSION,
        sha256: inventory.sha256,
    });
    let progress: Progress = Arc::new(|_, line| {
        assert!(!line.contains("SECRET_"));
        println!("{line}");
        Ok(())
    });
    fs::write(dir.join("catalog"), b"other")?;
    let attempt = worker
        .build(&owner, key, &job, &dir, progress.clone())
        .await;
    ensure!(
        attempt
            .err()
            .context("changed data reached assembly")?
            .to_string()
            .contains("sealed inputs")
    );
    fs::write(dir.join("catalog"), b"rules")?;
    job.recipe.health_path = "/wrong".into();
    let failure = worker
        .build(&owner, key, &job, &dir, progress.clone())
        .await
        .err()
        .context("204 was accepted")?;
    ensure!(
        failure.to_string().contains("did not become ready")
            && !format!("{failure:#}").contains("SECRET_"),
        "{failure:#}"
    );
    job.recipe.health_path = "/ready".into();
    let built = worker.build(&owner, key, &job, &dir, progress).await?;
    DockerWorker {
        settings: cfg.controller,
    }
    .cleanup(&owner, key, true)
    .await?;
    assert_eq!(built.base_image, base);
    assert!(built.image_bytes > 0);
    Ok(())
}
