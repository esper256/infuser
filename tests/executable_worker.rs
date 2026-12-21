use anyhow::{Context, Result, ensure};
use infuser::{
    config::Config,
    server_package::{
        Job, Seal,
        executable::{ARM64, Inventory, Target, VERSION, X86_64},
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
        "runtime":"executable","platform":Target::host()?.platform,"entry":"bin/duel",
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
        json!([Target::host()?.capability()])
    );
    let build = "apps/pond/builds/first";
    let request = json!({"manifest":{"schema_version":1,"app_id":"pond","title":"Pond","play_modes":["solo","multiplayer"],"solo_runtime":"client_only","server_start":"on_demand","sessions":{"policy":"multiple","max_players_per_session":2},
    "sdk":{"major":1,"api_major":1,"required_capabilities":["identity.v1","runtime_sessions.v1","connections.websocket.v1","sessions.v1"]},
    "multiplayer":{"mode":"dedicated","transport":"websocket","max_players":2,"join_policy":"anytime"}},"server_recipe":{"runtime":"executable","platform":Target::host()?.platform,"entry":"bin/duel","health_path":"/ready","startup_seconds":8}});
    let other = if Target::host()? == ARM64 {
        X86_64
    } else {
        ARM64
    };
    let mut mismatch = request.clone();
    mismatch["server_recipe"]["platform"] = json!(other.platform);
    assert_eq!(
        call("PUT", build).json(&mismatch).send().await?.status(),
        422
    );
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
    use infuser::{controller::now, store::Phase};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let published = call("POST", &format!("{build}/publish")).send().await?;
    ensure!(published.status() == 200, "{}", published.text().await?);
    assert!(!temp.path().join("server-keys/pond").exists());
    fs::create_dir_all(temp.path().join("server-keys"))?;
    fs::write(temp.path().join("server-keys/pond"), "SECRET_OLD_KEY")?;
    controller.acquire("pond", "player", now())?;
    let mut links = portal::SessionLinks::default();
    // Deliberately attach before the container exists, just once.
    links.sync(&p);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            controller.reconcile_step(now()).await?;

            let state = controller.snapshot();
            let game = &state.games["pond"];
            if game.phase == Phase::Ready {
                break;
            }
            ensure!(
                game.phase == Phase::Starting,
                "runtime failed: {:?}",
                game.error
            );
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    let state = controller.snapshot();
    let game = &state.games["pond"];
    assert!(controller.acquire("pond", "player", now())?["endpoint"].is_null());
    assert!(controller.web_address("pond", &game.attempt).is_err());
    let info = std::process::Command::new("docker")
        .args(["inspect", &game.name])
        .output()?;
    let inspect: serde_json::Value = serde_json::from_slice(&info.stdout)?;
    assert_eq!(inspect[0]["HostConfig"]["NetworkMode"], "none");
    assert_eq!(inspect[0]["NetworkSettings"]["Ports"], json!({}));
    assert!(!String::from_utf8_lossy(&info.stdout).contains("SECRET_OLD_KEY"));
    let mut child = tokio::process::Command::new("docker")
        .args(["exec", "-i", &game.name, "/infuser-guard", "gameplay"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    child.stdin.as_mut().unwrap().write_all(&[0, 255]).await?;
    let mut echoed = [0; 2];
    tokio::time::timeout(
        std::time::Duration::from_secs(4),
        child.stdout.as_mut().unwrap().read_exact(&mut echoed),
    )
    .await??;
    assert_eq!(echoed, [0, 255]);
    drop(child);
    let diagnostics = || call("GET", "apps/pond/server-diagnostics");
    let check_report = |report: &serde_json::Value| {
        assert_eq!(report["attempt"], game.attempt);
        assert_eq!(report["build_id"], "first");
        assert!(report["stdout"].as_str().unwrap().contains("SECRET_STDOUT"));
        assert!(
            report["stderr"]
                .as_str()
                .unwrap()
                .contains("fixture registered")
        );
        assert!(!report.to_string().contains("SECRET_BODY"));
        assert!(!report.to_string().contains("INFUSER_INSTANCE_TOKEN"));
    };
    let live = diagnostics()
        .send()
        .await?
        .error_for_status()?
        .json::<serde_json::Value>()
        .await?;
    assert!(live["live_error"].is_null());
    check_report(&live["live"]);
    controller.stop("pond")?;
    controller.reconcile(now()).await?;
    links.sync(&p);
    assert!(controller.snapshot().games["pond"].phase == Phase::Sleeping);
    let stopped = diagnostics()
        .send()
        .await?
        .error_for_status()?
        .json::<serde_json::Value>()
        .await?;
    assert!(stopped["live"].is_null());
    assert_eq!(stopped["recent"].as_array().unwrap().len(), 1);
    check_report(&stopped["recent"][0]);
    DockerWorker {
        settings: cfg.controller,
    }
    .cleanup(&controller.snapshot().owner, "pond/first", true)
    .await?;
    task.abort();
    Ok(())
}
