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

#[tokio::test]
#[ignore = "requires an isolated Docker engine and a staged executable base"]
async fn real_publisher_queue() -> Result<()> {
    use infuser::{controller::Controller, docker::Docker, platform, portal};
    if std::env::var_os("INFUSER_EXPECT_UNCONFINED").is_some() {
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    let base = std::env::var("INFUSER_TEST_EXECUTABLE_BASE")?;
    let cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\ndisk_reserve_mb=64\n[controller.executable_packaging]\nbase_image={:?}",
        temp.path(),
        base
    ))?;
    let controller = Arc::new(Controller::open(
        cfg.clone(),
        Arc::new(Docker {
            settings: cfg.controller.clone(),
        }),
    )?);
    let mut p = portal::Platform::open(controller.clone())?;
    p.enable_executable_worker().await?;
    let token =
        p.db.edit(|d| Ok(platform::credential(d, "pond", "publish", "runner")?.1))?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let router = portal::router(p.clone());
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let http = reqwest::Client::builder().no_proxy().build()?;
    let call = |method: &str, suffix: &str| {
        http.request(
            method.parse().unwrap(),
            format!("{origin}/api/publisher/{suffix}"),
        )
        .bearer_auth(&token)
        .header("host", "games.example.com")
    };
    let caps = call("GET", "capabilities")
        .send()
        .await?
        .error_for_status()?
        .json::<serde_json::Value>()
        .await?;
    assert_eq!(
        caps["server_packaging"]["recipes"],
        json!([infuser::server_package::executable::capability()])
    );
    let build = "apps/pond/builds/first";
    let request = json!({"manifest":{"schema_version":1,"app_id":"pond","title":"Pond","play_modes":["solo","multiplayer"],"solo_runtime":"client_only","server_start":"on_demand","sessions":{"policy":"multiple","max_players_per_session":2},
    "sdk":{"major":1,"api_major":1,"required_capabilities":["identity.v1","runtime_sessions.v1","connections.websocket.v1","sessions.v1"]},
    "multiplayer":{"mode":"dedicated","transport":"websocket","max_players":2,"join_policy":"anytime"}},"server_recipe":{"runtime":"executable","platform":"linux-x86_64","entry":"bin/duel","health_path":"/ready","startup_seconds":8}});
    let response = call("PUT", build).json(&request).send().await?;
    ensure!(
        response.status().is_success(),
        "draft {}",
        response.text().await?
    );
    let upload = |file: &str| call("PUT", &format!("{build}/server/files/{file}"));
    let finalize = || call("POST", &format!("{build}/server-build"));
    call("PUT", &format!("{build}/files/index.html"))
        .body("web")
        .send()
        .await?
        .error_for_status()?;
    assert_eq!(
        upload("bin/duel/data")
            .body("conflict")
            .send()
            .await?
            .status(),
        409
    );
    let mut binary = fs::read(std::env::var("INFUSER_TEST_STATIC_SERVER")?)?;
    binary.resize(infuser::server_package::SOURCE_FILE_BYTES + 1, 0);
    upload("bin/%64uel")
        .body(binary)
        .send()
        .await?
        .error_for_status()?;
    assert_eq!(upload("Bin/duel").body("alias").send().await?.status(), 409);
    assert_eq!(upload("keys.pem").body("no").send().await?.status(), 400);
    upload("catalog")
        .body("rules")
        .send()
        .await?
        .error_for_status()?;
    let source = temp.path().join("server-sources/pond/first");

    fs::write(source.join("catalog"), b"other")?;
    assert_eq!(finalize().send().await?.status(), 422);
    upload("catalog")
        .body("rules")
        .send()
        .await?
        .error_for_status()?;
    assert_eq!(finalize().send().await?.status(), 202);
    assert_eq!(upload("catalog").body("edit").send().await?.status(), 409);
    fs::write(source.join("extra"), b"changed")?;
    p.packaging_step().await?;
    assert_eq!(
        p.db.read()?.server_builds["pond/first"].state,
        infuser::server_package::Phase::Failed
    );
    assert_eq!(finalize().send().await?.status(), 422);
    fs::remove_file(source.join("extra"))?;
    assert_eq!(finalize().send().await?.status(), 202);
    p.packaging_step().await?;
    let data = p.db.read()?;
    let job = &data.server_builds["pond/first"];
    assert_eq!(
        job.state,
        infuser::server_package::Phase::Ready,
        "{}",
        job.logs
    );
    assert_eq!(job.artifact.as_ref().unwrap().base_image, base);
    assert!(!temp.path().join("content/pond/first/bin/duel").exists());
    assert!(controller.snapshot().build_reservation.is_none());
    DockerWorker {
        settings: cfg.controller,
    }
    .cleanup(&controller.snapshot().owner, "pond/first", true)
    .await?;
    task.abort();
    Ok(())
}
