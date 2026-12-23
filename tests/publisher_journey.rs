//! Run the shipped publisher against the real API over verified local TLS.
//! The same journey runs on Linux and both macOS architectures.
use anyhow::{Result, ensure};
use axum::{body::Body, extract::Request, middleware::Next, response::Response};
use infuser::{config::Config, controller::Controller, docker::Docker, platform, portal};
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Output, Stdio},
    sync::Arc,
};
use tokio::{io::AsyncWriteExt, net::TcpListener, process::Command};
use tokio_rustls::{TlsAcceptor, rustls};
#[path = "support/packager.rs"]
mod packaging;

struct TlsListener(TcpListener, TlsAcceptor);
impl axum::serve::Listener for TlsListener {
    type Io = tokio_rustls::server::TlsStream<tokio::net::TcpStream>;
    type Addr = SocketAddr;
    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let (socket, addr) = self.0.accept().await.unwrap();
            // A rejected/untrusted certificate must not stop subsequent clients.
            if let Ok(socket) = self.1.accept(socket).await {
                return (socket, addr);
            }
        }
    }
    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.0.local_addr()
    }
}
struct Running(tokio::task::JoinHandle<()>);
impl Drop for Running {
    fn drop(&mut self) {
        self.0.abort();
    }
}
async fn cli(cwd: &Path, args: &[&str], input: Option<&str>) -> Result<Output> {
    let binary = std::env::var_os("INFUSER_PUBLISHER_BIN")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_infuser-publisher").into());
    let mut child = Command::new(binary)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdin = child.stdin.take().unwrap();
    if let Some(input) = input {
        stdin.write_all(input.as_bytes()).await?;
    }
    drop(stdin);
    Ok(
        tokio::time::timeout(std::time::Duration::from_secs(30), child.wait_with_output())
            .await??,
    )
}
fn succeeded(output: Output) -> Result<String> {
    ensure!(
        output.status.success(),
        "publisher failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}

#[tokio::test]
async fn connect_publish_update_existing_web_project() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\ndisk_reserve_mb=64",
        root.join("server").display().to_string()
    ))?;
    cfg.controller.sdk_target_1 = infuser::config::TargetRollout::Accept;
    cfg.controller.node_packaging = Some(infuser::server_package::Settings {
        images: std::collections::BTreeMap::from([(
            "24".into(),
            format!("node@sha256:{}", "a".repeat(64)),
        )]),
        image_budget_mb: 2048,
    });
    platform::member(&cfg, "user@example.com", "Player", false, true)?;
    let controller = Arc::new(Controller::open(
        cfg.clone(),
        Arc::new(Docker {
            settings: cfg.controller.clone(),
        }),
    )?);
    let packager = Arc::new(packaging::Packager::default());
    let p = portal::Platform::open(controller)?.with_packager(packager.clone());
    let packaging = p.clone();
    let _worker = Running(tokio::spawn(async move {
        loop {
            packaging.packaging_step().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }));
    let db = p.db.clone();
    let token = infuser::store::secret();
    db.edit(|d| {
        d.owners
            .insert("existing-game".into(), "user@example.com".into());
        d.setup_claims.insert(
            platform::hash(&token),
            platform::SetupClaim {
                app: "existing-game".into(),
                owner: "user@example.com".into(),
                label: "Existing game".into(),
                expires: infuser::controller::now() + 3600,
            },
        );
        Ok(())
    })?;
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()])?;
    std::fs::write(root.join("test-ca.pem"), cert.cert.pem())?;
    let tls = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.cert.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into(),
        )?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("https://localhost:{}", listener.local_addr()?.port());
    let public_url = url.clone();
    // 0 keeps capabilities, 1 and 2 exercise file/build caps, 3 models an old host,
    // 4 and 5 model a malformed response and a quota failure during reuse.
    // 6 edits a pending upload, 7 edits a reused file, 8 advertises mandatory target 1.
    let advertised_limits = Arc::new(std::sync::atomic::AtomicU8::new(0));
    let limits = advertised_limits.clone();
    let transfers = Arc::new(std::sync::Mutex::new(Vec::new()));
    let traffic = transfers.clone();
    let script = root.join("Race/export/fix.js");
    // Model the HTTPS ingress, with an ephemeral port instead of privileged 443.
    // Only its advertised origin changes; claims/uploads/publication use real handlers.
    let router = portal::router(p).layer(axum::middleware::from_fn(
        move |mut req: Request, next: Next| {
            let public_url = public_url.clone();
            let limits = limits.clone();
            let traffic = traffic.clone();
            let script = script.clone();
            async move {
                let path = req.uri().path().to_owned();
                if path.contains("/files/") || path.ends_with("/reuse") {
                    let bytes = req.headers()["content-length"]
                        .to_str()
                        .unwrap()
                        .parse::<u64>()
                        .unwrap();
                    let name = path
                        .split_once("/files/")
                        .map_or("/reuse", |(_, name)| name);
                    traffic.lock().unwrap().push((name.to_owned(), bytes));
                }
                req.headers_mut()
                    .insert("host", "games.example.com".parse().unwrap());
                let response = next.run(req).await;
                let mode = limits.load(std::sync::atomic::Ordering::Acquire);
                if path.ends_with("/reuse") && mode == 6 {
                    std::fs::write(script, "edit").unwrap();
                } else if path.ends_with("/reuse") && mode == 7 {
                    // Same size, deterministically different mtime even on a coarse filesystem.
                    std::fs::write(&script, vec![b'Y'; 6144]).unwrap();
                    std::fs::File::open(script)
                        .unwrap()
                        .set_modified(std::time::UNIX_EPOCH)
                        .unwrap();
                }
                if path.ends_with("/reuse") && mode == 4 {
                    Response::new(Body::from(r#"{"reused":["index.html","index.html"]}"#))
                } else if path.ends_with("/reuse") && mode == 5 {
                    Response::builder()
                        .status(507)
                        .body(Body::from(r#"{"error":"content budget full"}"#))
                        .unwrap()
                } else if path == "/api/publisher/claim" && response.status().is_success() {
                    let (mut parts, body) = response.into_parts();
                    let bytes = axum::body::to_bytes(body, 16384).await.unwrap();
                    let mut connection: Value = serde_json::from_slice(&bytes).unwrap();
                    connection["api_url"] = json!(public_url);
                    parts.headers.remove("content-length");
                    Response::from_parts(
                        parts,
                        Body::from(serde_json::to_vec(&connection).unwrap()),
                    )
                } else if path == "/api/publisher/capabilities" && response.status().is_success() {
                    if !matches!(mode, 1..=3 | 8..=10) {
                        return response;
                    }
                    let (mut parts, body) = response.into_parts();
                    let bytes = axum::body::to_bytes(body, 65536).await.unwrap();
                    let mut caps: Value = serde_json::from_slice(&bytes).unwrap();
                    if mode == 10 {
                        caps["sdk_contract"]["required_target"] = json!(1);
                        caps["sdk_contract"]["eligibility"]["required_target_scope"] =
                            json!("web_v1");
                    } else if mode == 9 {
                        caps["server_packaging"]["recipes"] =
                            json!([infuser::server_package::executable::ARM64.capability()]);
                    } else if mode == 8 {
                        caps["sdk_contract"]["required_target"] = json!(1);
                        // Older require hosts predate the versioned eligibility field.
                        caps["sdk_contract"]
                            .as_object_mut()
                            .unwrap()
                            .remove("eligibility");
                    } else if mode == 1 {
                        caps["max_file_bytes"] = json!(4);
                    } else if mode == 2 {
                        caps["max_file_bytes"] = json!(1000);
                        caps["max_build_bytes"] = json!(10);
                    } else {
                        caps.as_object_mut().unwrap().remove("file_reuse");
                        caps["game_metadata"]["resolutions"] = json!(["hd", "native"]);
                    }
                    parts.headers.remove("content-length");
                    Response::from_parts(parts, Body::from(serde_json::to_vec(&caps).unwrap()))
                } else {
                    response
                }
            }
        },
    ));
    let _server = Running(tokio::spawn(async move {
        axum::serve(
            TlsListener(listener, TlsAcceptor::from(Arc::new(tls))),
            router,
        )
        .await
        .unwrap();
    }));
    let code = format!("infuser_setup_{token}\n");
    let connection = ".local/existing game.credentials.json";
    let connect = [
        "connect",
        "--server",
        &url,
        "--app",
        "existing-game",
        "--output",
        connection,
    ];
    // TLS is never disabled just to make an upload work.
    assert!(!cli(root, &connect, Some(&code)).await?.status.success());
    assert!(!root.join(connection).exists());
    assert_eq!(db.read()?.setup_claims.len(), 1);
    let connect: Vec<_> = connect
        .into_iter()
        .chain(["--ca-cert", "test-ca.pem"])
        .collect();
    let output = succeeded(cli(root, &connect, Some(&code)).await?)?;
    assert!(!output.contains(&token));
    assert_eq!(
        std::fs::metadata(root.join(connection))?
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let original = std::fs::read(root.join(connection))?;
    assert!(!cli(root, &connect, Some(&code)).await?.status.success());
    assert_eq!(std::fs::read(root.join(connection))?, original);
    let mut replay = connect.clone();
    replay[6] = ".local/replayed.credentials.json";
    let replayed = cli(root, &replay, Some(&code)).await?;
    assert!(!replayed.status.success());
    let replay_err = String::from_utf8_lossy(&replayed.stderr);
    assert!(replay_err.contains("(already_used)"), "{replay_err}");
    assert!(replay_err.contains("Refresh code"), "{replay_err}");
    assert!(
        replay_err.contains("other project directories"),
        "{replay_err}"
    );
    assert!(replay_err.contains("existing-game"), "{replay_err}");
    assert!(!replay_err.contains(&token), "{replay_err}");
    assert!(!root.join(replay[6]).exists());
    assert!(db.read()?.setup_claims.is_empty());
    let mut invalid_connect = connect.clone();
    invalid_connect[6] = ".local/invalid.credentials.json";
    let invalid = cli(
        root,
        &invalid_connect,
        Some(&format!("infuser_setup_{}\n", "ab".repeat(32))),
    )
    .await?;
    assert!(!invalid.status.success());
    let invalid_err = String::from_utf8_lossy(&invalid.stderr);
    assert!(invalid_err.contains("(invalid)"), "{invalid_err}");
    assert!(!invalid_err.contains("already_used"), "{invalid_err}");
    let expired_token = infuser::store::secret();
    db.edit(|d| {
        d.setup_claims.insert(
            platform::hash(&expired_token),
            platform::SetupClaim {
                app: "existing-game".into(),
                owner: "user@example.com".into(),
                label: "Existing game".into(),
                expires: infuser::controller::now().saturating_sub(5),
            },
        );
        Ok(())
    })?;
    let mut expired_connect = connect.clone();
    expired_connect[6] = ".local/expired.credentials.json";
    let expired = cli(
        root,
        &expired_connect,
        Some(&format!("infuser_setup_{expired_token}\n")),
    )
    .await?;
    assert!(!expired.status.success());
    let expired_err = String::from_utf8_lossy(&expired.stderr);
    assert!(expired_err.contains("(expired)"), "{expired_err}");
    assert!(expired_err.contains("410"), "{expired_err}");
    assert!(!root.join(expired_connect[6]).exists());

    succeeded(
        cli(
            root,
            &["sdk", "init", "sample", "--engine", "web", "--target", "1"],
            None,
        )
        .await?,
    )?;
    let checked = cli(
        root,
        &[
            "sdk",
            "check",
            "sample",
            "--credentials",
            connection,
            "--ca-cert",
            "test-ca.pem",
        ],
        None,
    )
    .await?;
    assert!(succeeded(checked)?.contains("Nothing published"));

    let project = root.join("Already made game");
    let export = project.join("web export");
    std::fs::create_dir_all(export.join("assets"))?;
    std::fs::write(
        project.join("package.json"),
        r#"{"devDependencies":{"vite":"*","three":"*"}}"#,
    )?;
    std::fs::write(
        project.join("infuser.game.json"),
        serde_json::to_vec(&json!({
            "title":"Already Made", "play_modes":["solo"],
            "sdk":{"major":1,"api_major":1,"required_capabilities":["identity.v1"]}
        }))?,
    )?;
    std::fs::write(
        export.join("index.html"),
        "<html><head></head><body>Game</body></html>",
    )?;
    std::fs::write(export.join("assets/level one@2.js"), b"first version")?;
    // A Unity source project must use an explicit export; never upload Library.
    std::fs::create_dir_all(project.join("ProjectSettings"))?;
    std::fs::create_dir_all(project.join("Library"))?;
    std::fs::write(
        project.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.3.0f1",
    )?;
    std::fs::write(project.join("Library/private-cache"), "not a web asset")?;
    let missing_export = cli(
        root,
        &[
            "publish",
            connection,
            "Already made game",
            "--ca-cert",
            "test-ca.pem",
        ],
        None,
    )
    .await?;
    assert!(!missing_export.status.success());
    assert!(String::from_utf8_lossy(&missing_export.stderr).contains("Unity project detected"));
    let publish = [
        "publish",
        connection,
        "Already made game",
        "--web-dir",
        "web export",
        "--ca-cert",
        "test-ca.pem",
    ];
    std::fs::create_dir_all(project.join("Assets/Infuser"))?;
    let missing_bridge = cli(root, &publish, None).await?;
    assert!(!missing_bridge.status.success());
    assert!(String::from_utf8_lossy(&missing_bridge.stderr).contains("infuser-unity.mjs"));
    std::fs::remove_dir(project.join("Assets/Infuser"))?;
    std::fs::create_dir_all(project.join("Packages"))?;
    std::fs::write(
        project.join("Packages/manifest.json"),
        r#"{"dependencies":{"org.infuser.unity-web":"file:../../sdk/unity"}}"#,
    )?;
    let missing_package_bridge = cli(root, &publish, None).await?;
    assert!(!missing_package_bridge.status.success());
    assert!(String::from_utf8_lossy(&missing_package_bridge.stderr).contains("infuser-unity.mjs"));
    std::fs::write(
        export.join("infuser-unity.mjs"),
        include_str!("../sdk/unity/Assets/Infuser/Web/bridge.mjs"),
    )?;
    assert!(succeeded(cli(root, &publish, None).await?)?.contains("Ready in the Library"));
    let first = db.read()?.apps["existing-game"].build.clone();
    let content = cfg.controller.state_dir.join("content/existing-game");
    assert_eq!(
        std::fs::read(content.join(&first).join("index.html"))?,
        std::fs::read(export.join("index.html"))?
    );
    assert_eq!(
        std::fs::read(content.join(&first).join("assets/level one@2.js"))?,
        b"first version"
    );
    assert!(!std::fs::read_to_string(export.join("index.html"))?.contains("/_infuser"));
    assert!(!content.join(&first).join("Library").exists());
    assert!(!content.join(&first).join("ProjectSettings").exists());
    std::fs::write(export.join("assets/level one@2.js"), b"second version")?;
    let settings_path = project.join("infuser.game.json");
    let mut settings: Value = serde_json::from_slice(&std::fs::read(&settings_path)?)?;
    settings["orientation"] = json!("diagonal");
    std::fs::write(&settings_path, serde_json::to_vec(&settings)?)?;
    assert!(!cli(root, &publish, None).await?.status.success());
    settings["orientation"] = json!("portrait");
    settings["resolution"] = json!("game_managed");
    std::fs::write(&settings_path, serde_json::to_vec(&settings)?)?;
    advertised_limits.store(3, std::sync::atomic::Ordering::Release);
    let unsupported = cli(root, &publish, None).await?;
    assert!(!unsupported.status.success());
    assert!(
        String::from_utf8_lossy(&unsupported.stderr)
            .contains("does not advertise game-managed rendering")
    );
    assert_eq!(db.read()?.builds.len(), 1, "must not upload an HD fallback");
    advertised_limits.store(8, std::sync::atomic::Ordering::Release);
    let required = cli(root, &publish, None).await?;
    assert!(!required.status.success());
    assert!(String::from_utf8_lossy(&required.stderr).contains("docs/sdk-upgrades.md"));
    assert_eq!(db.read()?.builds.len(), 1, "SDK check must precede upload");
    // An older require host still accepts non-Godot browser Wasm updates.
    std::fs::write(export.join("run.wasm"), b"\0asm\x01\0\0\0")?;
    succeeded(cli(root, &publish, None).await?)?;
    advertised_limits.store(10, std::sync::atomic::Ordering::Release);
    let expanded = cli(root, &publish, None).await?;
    assert!(!expanded.status.success());
    assert!(String::from_utf8_lossy(&expanded.stderr).contains("docs/sdk-upgrades.md"));
    assert_eq!(
        db.read()?.builds.len(),
        2,
        "expanded requirement must precede upload"
    );
    std::fs::remove_file(export.join("run.wasm"))?;
    advertised_limits.store(0, std::sync::atomic::Ordering::Release);
    let data = db.read()?;
    let second = data.apps["existing-game"].build.clone();
    assert_ne!(first, second);
    use infuser::manifest::{Orientation, Resolution};
    assert_eq!(
        data.builds[&format!("existing-game/{first}")]
            .manifest
            .orientation,
        Orientation::Landscape
    );
    assert_eq!(
        data.builds[&format!("existing-game/{first}")]
            .manifest
            .resolution,
        Resolution::Hd
    );
    assert_eq!(
        data.builds[&format!("existing-game/{second}")]
            .manifest
            .orientation,
        Orientation::Portrait
    );
    assert_eq!(
        data.builds[&format!("existing-game/{second}")]
            .manifest
            .resolution,
        Resolution::GameManaged
    );
    assert_eq!(data.apps.len(), 1);
    assert_eq!(data.credentials.len(), 1);
    assert_eq!(data.builds.len(), 2);
    assert_eq!(
        data.builds[&format!("existing-game/{second}")]
            .manifest
            .title,
        "Already Made"
    );
    assert_eq!(
        std::fs::read(content.join(&second).join("assets/level one@2.js"))?,
        b"second version"
    );
    assert_eq!(
        std::fs::read(content.join(&first).join("assets/level one@2.js"))?,
        b"first version"
    );
    // A mistakenly exported credential cannot replace the good release.
    std::fs::write(export.join("oops.credentials.json"), b"private")?;
    assert!(!cli(root, &publish, None).await?.status.success());
    assert_eq!(db.read()?.apps["existing-game"].build, second);
    assert_eq!(std::fs::read(root.join(connection))?, original);
    std::fs::remove_file(export.join("oops.credentials.json"))?;
    // The same agent upgrades this existing game to dedicated multiplayer. No
    // Docker installation, new game identity or new credential is involved.
    let source = project.join("game server");
    std::fs::create_dir(&source)?;
    std::fs::write(
        source.join("package.json"),
        r#"{"name":"fixture","version":"1.0.0"}"#,
    )?;
    std::fs::write(
        source.join("package-lock.json"),
        r#"{"name":"fixture","version":"1.0.0","lockfileVersion":3,"packages":{"":{"name":"fixture","version":"1.0.0"}}}"#,
    )?;
    std::fs::write(source.join("server.js"), "// fixture server")?;
    let owner = platform::hash("user@example.com");
    db.save_write(&owner, "existing-game", "progress", 0, &json!({"level":7}))?;
    let mut settings: Value =
        serde_json::from_slice(&std::fs::read(project.join("infuser.game.json"))?)?;
    settings["play_modes"] = json!(["solo", "multiplayer"]);
    settings["solo_runtime"] = json!("shared_server");
    settings["server_start"] = json!("on_demand");
    settings["multiplayer"] =
        json!({"mode":"dedicated","transport":"websocket","max_players":8,"join_policy":"anytime"});
    let before = db.read()?.builds.len();
    settings["server"] = json!({"runtime":"executable","platform":"linux-x86_64","dir":"game server","entry":"duel"});
    std::fs::write(&settings_path, serde_json::to_vec(&settings)?)?;
    let missing = cli(root, &publish, None).await?;
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("executable recipe v1"));
    assert_eq!(
        db.read()?.builds.len(),
        before,
        "an unsupported host must not get a draft"
    );
    advertised_limits.store(9, std::sync::atomic::Ordering::Release);
    let mismatch = cli(root, &publish, None).await?;
    assert!(!mismatch.status.success());
    assert!(String::from_utf8_lossy(&mismatch.stderr).contains("linux-arm64"));
    assert_eq!(db.read()?.builds.len(), before);
    settings["server"]["platform"] = json!("linux-arm64");
    settings["server"]["dir"] = json!("web export/assets");
    std::fs::write(&settings_path, serde_json::to_vec(&settings)?)?;
    let overlapping = cli(root, &publish, None).await?;
    assert!(!overlapping.status.success());
    assert!(String::from_utf8_lossy(&overlapping.stderr).contains("disjoint"));
    assert_eq!(db.read()?.builds.len(), before);
    advertised_limits.store(0, std::sync::atomic::Ordering::Release);
    settings["server"] =
        json!({"runtime":"node","node_major":24,"dir":"game server","entry":"server.js"});
    std::fs::write(
        project.join("infuser.game.json"),
        serde_json::to_vec(&settings)?,
    )?;
    let output = succeeded(cli(root, &publish, None).await?)?;
    assert!(output.contains("Server: ready"));
    let upgraded = db.read()?;
    assert_eq!(upgraded.apps.len(), 1);
    let active = &upgraded.apps["existing-game"].build;
    assert_ne!(active, &second);
    assert_eq!(
        upgraded.builds[&format!("existing-game/{active}")]
            .manifest
            .play_modes
            .len(),
        2
    );
    assert!(
        upgraded.builds[&format!("existing-game/{active}")]
            .server
            .is_some()
    );
    assert_eq!(
        upgraded.server_builds[&format!("existing-game/{active}")].state,
        infuser::server_package::Phase::Ready
    );
    assert!(!content.join(active).join("server.js").exists());
    assert_eq!(
        db.save_read(&owner, "existing-game", "progress")?.1,
        json!({"level":7})
    );
    assert_eq!(std::fs::read(root.join(connection))?, original);
    packager
        .fail_next
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(!cli(root, &publish, None).await?.status.success());
    assert_eq!(
        &db.read()?.apps["existing-game"].build,
        active,
        "failed server check must preserve the old client/server pair"
    );
    let live_caps: Value = reqwest::Client::builder()
        .add_root_certificate(reqwest::Certificate::from_pem(&std::fs::read(
            root.join("test-ca.pem"),
        )?)?)
        .build()?
        .get(format!("{url}/api/publisher/capabilities"))
        .header("host", "games.example.com")
        .bearer_auth(
            serde_json::from_slice::<Value>(&std::fs::read(root.join(connection))?)?["token"]
                .as_str()
                .unwrap(),
        )
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(
        live_caps["active_build"]["play_modes"],
        json!(["solo", "multiplayer"])
    );
    assert_eq!(live_caps["active_build"]["server"], json!(true));
    // An intentional solo update still publishes, and must say that it drops
    // the live multiplayer build and its server.
    let mut solo_settings: Value =
        serde_json::from_slice(&std::fs::read(project.join("infuser.game.json"))?)?;
    solo_settings["play_modes"] = json!(["solo"]);
    solo_settings["solo_runtime"] = json!("client_only");
    if let Some(object) = solo_settings.as_object_mut() {
        object.remove("multiplayer");
        object.remove("server");
        object.remove("server_start");
    }
    std::fs::write(
        project.join("infuser.game.json"),
        serde_json::to_vec(&solo_settings)?,
    )?;
    let dropped = succeeded(cli(root, &publish, None).await?)?;
    assert!(dropped.contains("Play modes: solo."), "{dropped}");
    assert!(
        dropped.contains("Warning:") && dropped.contains("drops multiplayer and the game server"),
        "{dropped}"
    );
    assert!(dropped.contains("Ready in the Library."), "{dropped}");
    let solo_live = db.read()?;
    let solo_build =
        &solo_live.builds[&format!("existing-game/{}", solo_live.apps["existing-game"].build)];
    assert_eq!(
        solo_build.manifest.play_modes,
        vec![infuser::manifest::PlayMode::Solo]
    );
    assert!(solo_build.server.is_none());
    // One publish includes a playable web entry and both indexed native archives.
    let godot = root.join("Godot game");
    for dir in ["web", "linux", "windows"] {
        std::fs::create_dir_all(godot.join(dir))?;
    }
    std::fs::write(godot.join("project.godot"), "config_version=5")?;
    std::fs::write(
        godot.join("web/index.html"),
        "<html><head></head><body>Pond Web</body></html>",
    )?;
    std::fs::write(godot.join("web/pond.pck"), b"web export")?;
    std::fs::write(godot.join("linux/pond"), b"\x7fELFfixture")?;
    std::fs::write(godot.join("windows/pond.exe"), b"MZfixture")?;
    let both = [
        "publish",
        connection,
        "Godot game",
        "--solo",
        "--web-dir",
        "web",
        "--native-linux",
        "linux",
        "--native-windows",
        "windows",
        "--ca-cert",
        "test-ca.pem",
    ];
    succeeded(cli(root, &both, None).await?)?;
    let state = db.read()?;
    assert_eq!(state.apps.len(), 1);
    let build = content.join(&state.apps["existing-game"].build);
    assert!(std::fs::read_to_string(build.join("index.html"))?.contains("Pond Web"));
    assert_eq!(std::fs::read(build.join("pond.pck"))?, b"web export");
    let bundle = infuser::native::read(&build)?.unwrap();
    assert!(!bundle.native_only);
    for platform in ["linux-x86_64", "windows-x86_64"] {
        assert!(build.join(&bundle.platforms[platform].archive).is_file());
        assert_eq!(bundle.platforms[platform].sdk_pipe, None);
    }
    let config = godot.join("infuser.game.json");
    let mut settings =
        json!({"play_modes":["solo"], "native_linux":"linux", "native_windows":"windows"});
    std::fs::write(&config, serde_json::to_vec(&settings)?)?;
    let update = [
        "publish",
        connection,
        "Godot game",
        "--web-dir",
        "web",
        "--ca-cert",
        "test-ca.pem",
    ];
    succeeded(cli(root, &update, None).await?)?;
    let updated = db.read()?.apps["existing-game"].build.clone();
    assert_ne!(updated, state.apps["existing-game"].build);
    let published = content.join(&updated);
    let bundle = infuser::native::read(&published)?.unwrap();
    assert!(!bundle.native_only);
    for platform in ["linux-x86_64", "windows-x86_64"] {
        assert!(
            published
                .join(&bundle.platforms[platform].archive)
                .is_file()
        );
    }
    // A missing or empty configured export cannot silently remove that platform.
    settings["native_linux"] = json!("unfinished");
    std::fs::write(&config, serde_json::to_vec(&settings)?)?;
    for empty in [false, true] {
        if empty {
            std::fs::create_dir(godot.join("unfinished"))?;
        }
        let output = cli(root, &update, None).await?;
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("native_linux"));
        assert_eq!(db.read()?.apps["existing-game"].build, updated);
    }
    // A native-only project can override its configured Linux export on the command line.
    settings["native_only"] = json!(true);
    std::fs::write(&config, serde_json::to_vec(&settings)?)?;
    let mut override_linux = update.to_vec();
    override_linux.extend(["--native-linux", "linux"]);
    succeeded(cli(root, &override_linux, None).await?)?;
    let native_only_build = content.join(&db.read()?.apps["existing-game"].build);
    assert!(
        infuser::native::read(&native_only_build)?
            .unwrap()
            .native_only
    );
    {
        let mut pilot = json!({"play_modes":["solo"], "sdk":{"target":1},
            "native_linux":"linux", "native_windows":"windows"});
        std::fs::write(&config, serde_json::to_vec(&pilot)?)?;
        let failed = cli(root, &update, None).await?;
        assert!(!failed.status.success());
        assert!(String::from_utf8_lossy(&failed.stderr).contains("windows-x86_64"));
        pilot.as_object_mut().unwrap().remove("native_windows");
        std::fs::write(&config, serde_json::to_vec(&pilot)?)?;
        succeeded(cli(root, &update, None).await?)?;
        let active = content.join(&db.read()?.apps["existing-game"].build);
        let native = infuser::native::read(&active)?.unwrap();
        assert_eq!(native.platforms["linux-x86_64"].sdk_pipe, Some(1));
        pilot.as_object_mut().unwrap().remove("sdk");
        std::fs::write(&config, serde_json::to_vec(&pilot)?)?;
        let failed = cli(root, &update, None).await?;
        assert!(!failed.status.success());
        assert!(String::from_utf8_lossy(&failed.stderr).contains("Restore sdk.target"));
        assert_eq!(
            active,
            content.join(&db.read()?.apps["existing-game"].build)
        );
        assert!(!native.native_only);
    }
    let tight = root.join("Too big");
    let tight_export = tight.join("export");
    std::fs::create_dir_all(&tight_export)?;
    std::fs::write(tight_export.join("index.html"), b"ok")?;
    std::fs::write(tight_export.join("pond.pck"), vec![0; 5])?;
    let before = db.read()?;
    let active = before.apps["existing-game"].build.clone();
    let builds = before.builds.len();
    advertised_limits.store(1, std::sync::atomic::Ordering::Release);
    let publish_tight = [
        "publish",
        connection,
        "Too big",
        "--solo",
        "--web-dir",
        "export",
        "--ca-cert",
        "test-ca.pem",
    ];
    let too_big = cli(root, &publish_tight, None).await?;
    assert!(!too_big.status.success());
    let err = String::from_utf8_lossy(&too_big.stderr);
    assert!(err.contains("pond.pck"), "{err}");
    assert!(err.contains("max_file_bytes"), "{err}");
    assert!(err.contains("Nothing was uploaded"), "{err}");
    assert_eq!(db.read()?.apps["existing-game"].build, active);
    assert_eq!(db.read()?.builds.len(), builds);
    std::fs::write(tight_export.join("pond.pck"), vec![0; 6])?;
    std::fs::write(tight_export.join("extra.js"), vec![0; 6])?;
    advertised_limits.store(2, std::sync::atomic::Ordering::Release);
    let over_build = cli(root, &publish_tight, None).await?;
    assert!(!over_build.status.success());
    let err = String::from_utf8_lossy(&over_build.stderr);
    assert!(err.contains("max_build_bytes"), "{err}");
    assert!(err.contains("extra.js"), "{err}");
    assert!(!err.contains("pond.pck is"), "{err}");
    assert_eq!(db.read()?.apps["existing-game"].build, active);
    assert_eq!(db.read()?.builds.len(), builds);

    // A fresh game, with a private beta before its first public release.
    let (_, token) = db.edit(|d| {
        d.owners.insert("race".into(), "user@example.com".into());
        platform::credential(d, "race", "publish", "fixture")
    })?;
    let credentials = ".local/race.credentials.json";
    std::fs::write(
        root.join(credentials),
        serde_json::to_vec(&json!({"api_url":url, "app_id":"race", "token":token}))?,
    )?;
    let race = root.join("Race/export");
    std::fs::create_dir_all(&race)?;
    for (name, size) in [
        ("gpu.wasm", 100 * 1024),
        ("gl.wasm", 98 * 1024),
        ("gpu.wasm.br", 26 * 1024),
        ("gl.wasm.br", 25 * 1024),
        ("fix.js", 6144),
        ("index.html", 442),
    ] {
        std::fs::write(race.join(name), vec![b' '; size])?;
    }
    for i in 0..5 {
        std::fs::write(race.join(format!("asset{i}.dat")), vec![0; 320])?;
    }
    let publish = [
        "publish",
        credentials,
        "Race",
        "--solo",
        "--web-dir",
        "export",
        "--ca-cert",
        "test-ca.pem",
    ];
    let mut beta = publish.to_vec();
    beta.push("--beta");
    let take = || std::mem::take(&mut *transfers.lock().unwrap());
    take();
    advertised_limits.store(0, std::sync::atomic::Ordering::Release);
    succeeded(cli(root, &beta, None).await?)?;
    let first = take();
    assert_eq!(first.len(), 12);
    assert_eq!(first[0].0, "/reuse");
    std::fs::write(race.join("fix.js"), vec![b'X'; 6144])?;
    let output = succeeded(cli(root, &beta, None).await?)?;
    assert!(output.contains("Reused 10 files"), "{output}");
    let update = take();
    assert_eq!(update, [first[0].clone(), ("fix.js".into(), 6144)]);
    let content = cfg.controller.state_dir.join("content/race");
    let held = db.read()?.held_build("race").unwrap().to_owned();
    // Exercise an older held beta, not just a same-second tie.
    db.edit(|d| {
        d.builds.get_mut(&format!("race/{held}")).unwrap().created = 1;
        Ok(())
    })?;
    succeeded(cli(root, &publish, None).await?)?;
    assert_eq!(take(), [first[0].clone()]);
    let live = db.read()?.apps["race"].build.clone();
    assert_ne!(live, held);
    assert_eq!(db.read()?.held_build("race"), Some(held.as_str()));
    for entry in std::fs::read_dir(&race)? {
        let entry = entry?;
        assert_eq!(
            std::fs::read(entry.path())?,
            std::fs::read(content.join(&live).join(entry.file_name()))?
        );
    }

    // The beta changes a compressed variant and removes two files. The
    // next release can combine that beta with one file from the live build.
    std::fs::rename(race.join("asset0.dat"), race.join("new.dat"))?;
    std::fs::remove_file(race.join("asset1.dat"))?;
    std::fs::write(race.join("gl.wasm.br"), b"changed")?;
    succeeded(cli(root, &beta, None).await?)?;
    assert_eq!(
        &take()[1..],
        &[("gl.wasm.br".into(), 7), ("new.dat".into(), 320)]
    );
    std::fs::copy(
        content.join(live).join("asset1.dat"),
        race.join("asset1.dat"),
    )?;
    succeeded(cli(root, &publish, None).await?)?;
    let mixed = take();
    assert_eq!(mixed.len(), 1);
    assert_eq!(mixed[0].0, "/reuse");
    let active = content.join(&db.read()?.apps["race"].build);
    assert!(!active.join("asset0.dat").exists());
    assert_eq!(std::fs::read(active.join("gl.wasm.br"))?, b"changed");
    assert!(active.join("asset1.dat").exists());

    advertised_limits.store(3, std::sync::atomic::Ordering::Release);
    succeeded(cli(root, &publish, None).await?)?;
    let legacy = take();
    assert_eq!(legacy.len(), 11);
    assert!(legacy.iter().all(|(path, _)| path != "/reuse"));

    // A rejected or malformed handshake cannot trigger a full upload or publish
    // a draft, even after the host has committed part of a batch.
    let live = db.read()?.apps["race"].build.clone();
    for (mode, error) in [
        (7, "changed during publication"),
        (4, "duplicate reused path"),
        (5, "content budget full"),
        (6, "changed during publication"),
    ] {
        if mode == 6 {
            std::fs::write(race.join("fix.js"), "new")?;
        }
        advertised_limits.store(mode, std::sync::atomic::Ordering::Release);
        let failed = cli(root, &publish, None).await?;
        assert!(!failed.status.success());
        assert!(String::from_utf8_lossy(&failed.stderr).contains(error));
        let calls = take();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "/reuse");
        assert_eq!(db.read()?.apps["race"].build, live);
    }

    // The 129th file needs a second request. Both must finish before any PUT.
    advertised_limits.store(0, std::sync::atomic::Ordering::Release);
    for i in 0..118 {
        std::fs::write(race.join(format!("extra{i}.dat")), b"x")?;
    }
    succeeded(cli(root, &publish, None).await?)?;
    let calls = take();
    assert_eq!(calls.len(), 2 + 118 + 1);
    assert!(calls[..2].iter().all(|(path, _)| path == "/reuse"));
    assert!(calls[2..].iter().all(|(path, _)| path != "/reuse"));
    Ok(())
}
