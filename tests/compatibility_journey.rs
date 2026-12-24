use anyhow::Result;
use axum::{
    Router,
    http::{HeaderMap, StatusCode},
    routing::get,
};
use base64::Engine;
use infuser::config::TargetRollout;
use infuser::{config::Config, controller::Controller, docker::Docker, platform, portal};
use reqwest::Method;
use serde_json::{Value, json};
use std::sync::Arc;
struct Running(tokio::task::JoinHandle<()>);
impl Drop for Running {
    fn drop(&mut self) {
        self.0.abort();
    }
}
async fn serve(router: Router) -> Result<(String, Running)> {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", l.local_addr()?);
    Ok((
        url,
        Running(tokio::spawn(async move {
            axum::serve(l, router).await.unwrap()
        })),
    ))
}
const HOST: &str = "games.example.com";
async fn value(r: reqwest::RequestBuilder) -> Result<Value> {
    let r = r.send().await?;
    let status = r.status();
    let v = r.json().await?;
    anyhow::ensure!(status.is_success(), "{status}: {v}");
    Ok(v)
}
async fn fixture(
    root: &std::path::Path,
    rollout: TargetRollout,
    records: bool,
) -> Result<(portal::Platform, Running)> {
    let (auth_url, _auth) = serve(Router::new().route(
        "/auth",
        get(|h: HeaderMap| async move {
            match h.get("cookie").and_then(|v| v.to_str().ok()) {
                Some("member=admin") => (
                    StatusCode::ACCEPTED,
                    [
                        ("X-Auth-Request-Email", "admin@example.com"),
                        ("X-Auth-Request-User", "admin@example.com"),
                    ],
                ),
                Some("member=user") => (
                    StatusCode::ACCEPTED,
                    [
                        ("X-Auth-Request-Email", "user@example.com"),
                        ("X-Auth-Request-User", "user@example.com"),
                    ],
                ),
                _ => (
                    StatusCode::UNAUTHORIZED,
                    [("X-Auth-Request-Email", ""), ("X-Auth-Request-User", "")],
                ),
            }
        }),
    ))
    .await?;
    let mut cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\nauth_url={:?}\ndisk_reserve_mb=64",
        root.display().to_string(),
        format!("{auth_url}/auth")
    ))?;
    cfg.controller.sdk_target_1 = rollout;
    cfg.controller.sdk_records = records;
    platform::member(&cfg, "admin@example.com", "Admin", true, true)?;
    platform::member(&cfg, "user@example.com", "User", false, true)?;
    let p = portal::Platform::open(Arc::new(Controller::open(
        cfg.clone(),
        Arc::new(Docker {
            settings: cfg.controller.clone(),
        }),
    )?))?;
    Ok((p, _auth))
}

// tests/sdk_changeover.sh reopens just this disposable installation with
// different policies. No remote host or application credentials are accepted.
#[tokio::test]
#[ignore = "run via tests/sdk_changeover.sh"]
async fn changeover() -> Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("SDK_TEST_DIR")?);
    anyhow::ensure!(dir.join("disposable").exists());
    let root = dir.join("state");
    let phase = std::env::var("SDK_TEST_PHASE")?;
    if phase == "refuse" {
        // Reproduce the pre-target writer's unconditional catalog edit on open.
        // Even a writer that knows only the preview table must fail closed.
        let db = rusqlite::Connection::open(root.join("platform.sqlite"))?;
        let error = db
            .execute("UPDATE platform SET data=data WHERE id=1", [])
            .unwrap_err();
        anyhow::ensure!(error.to_string().contains("compatible host"), "{error}");
        let error = db.execute("DELETE FROM sdk_manifests", []).unwrap_err();
        anyhow::ensure!(
            error.to_string().contains("SDK target would be lost"),
            "{error}"
        );
        let restored = platform::Database::open(&root)?.read()?;
        assert!(
            restored
                .builds
                .values()
                .any(|b| b.manifest.sdk.as_ref().and_then(|s| s.target) == Some(1))
        );
        return Ok(());
    }
    let (rollout, records) = match phase.as_str() {
        "publish" => (TargetRollout::Accept, false),
        "pause" | "rollback" => (TargetRollout::Off, false),
        "upgrade" | "reenable" => (TargetRollout::Recommend, true),
        _ => anyhow::bail!("unexpected phase"),
    };
    let (p, _auth) = fixture(&root, rollout, records).await?;
    let (url, _server) = serve(portal::router(p)).await?;
    let status = tokio::process::Command::new(
        std::env::var("INFUSER_TEST_NODE").unwrap_or_else(|_| "node".into()),
    )
    .args(["tests/compat_client.mjs", &url, "changeover", &phase])
    .status()
    .await?;
    anyhow::ensure!(status.success(), "changeover {phase} failed");
    let db = rusqlite::Connection::open(root.join("platform.sqlite"))?;
    let count: i64 = db.query_row(
        "SELECT count(*) FROM sdk_progress WHERE kind='award'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(count, if phase == "publish" { 0 } else { 1 });
    // Older writers open this view for an unconditional catalog edit.
    let error = db
        .execute("UPDATE platform SET data=data WHERE id=1", [])
        .unwrap_err();
    anyhow::ensure!(error.to_string().contains("compatible host"), "{error}");
    if phase == "upgrade" {
        let copy = dir.join("backup");
        std::fs::create_dir_all(&copy)?;
        let path = copy.join("platform.sqlite");
        db.execute("VACUUM INTO ?1", [path.to_str().unwrap()])?;
        // Exercise an equivalent writer on the backup only. The original
        // installation must remain readable by an earlier release.
        let backup = rusqlite::Connection::open(&path)?;
        let raw: String =
            backup.query_row("SELECT declaration FROM sdk_targets", [], |r| r.get(0))?;
        let reordered = serde_json::to_string_pretty(&serde_json::from_str::<Value>(&raw)?)?;
        assert_ne!(raw, reordered);
        backup.execute("UPDATE sdk_targets SET declaration=?1", [&reordered])?;
        let reopened = platform::Database::open(&copy)?;
        let restored = reopened.read()?;
        assert_eq!(
            backup.query_row("SELECT declaration FROM sdk_targets", [], |r| r
                .get::<_, String>(0))?,
            reordered
        );
        let changed = reopened.edit(|d| {
            let build = d.builds.values_mut().next().unwrap();
            build
                .manifest
                .sdk
                .as_mut()
                .unwrap()
                .required_capabilities
                .push("identity.v1".into());
            Ok(())
        });
        assert!(
            changed
                .unwrap_err()
                .to_string()
                .contains("SDK targets are immutable")
        );
        assert_eq!(
            restored
                .builds
                .values()
                .next()
                .unwrap()
                .manifest
                .sdk
                .as_ref()
                .unwrap()
                .target,
            Some(1)
        );
        let recorded: String = rusqlite::Connection::open(path)?.query_row(
            "SELECT source FROM sdk_progress WHERE id='win'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(recorded, "restore");
    }
    Ok(())
}

#[tokio::test]
async fn target_admission_beta_and_player_records() -> Result<()> {
    exercise_rollout(TargetRollout::Recommend, true, "active").await
}

#[tokio::test]
async fn default_release_reads_targets_without_enabling_publication() -> Result<()> {
    let cfg: Config = toml::from_str("[controller]")?;
    assert!(!cfg.controller.accepts_target_1());
    assert!(!cfg.controller.sdk_records_enabled());
    exercise_rollout(
        cfg.controller.sdk_target_1,
        cfg.controller.sdk_records,
        "preview",
    )
    .await
}

#[tokio::test]
async fn acceptance_does_not_require_recommendations_or_records() -> Result<()> {
    exercise_rollout(TargetRollout::Accept, false, "dormant").await
}

#[tokio::test]
async fn require_is_enforced_only_for_new_publications() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cfg: Config = toml::from_str("[controller]\nsdk_target_1='require'")?;
    assert!(cfg.controller.requires_target_1());
    run_rollout(
        dir.path(),
        TargetRollout::Recommend,
        false,
        "before-require",
    )
    .await?;
    // Simulate an upgrade from storage clocks that counted both public and
    // private successes. Only the current live release can be backfilled.
    rusqlite::Connection::open(dir.path().join("platform.sqlite"))?.execute(
        "ALTER TABLE build_storage_lifecycle DROP COLUMN was_live",
        [],
    )?;
    run_rollout(dir.path(), cfg.controller.sdk_target_1, false, "require").await
}

#[tokio::test]
async fn expanded_web_requirement_is_an_explicit_choice() -> Result<()> {
    let cfg: Config = toml::from_str("[controller]\nsdk_target_1='require_web_v1'")?;
    assert!(cfg.controller.requires_target_1() && cfg.controller.recommends_target_1());
    exercise_rollout(cfg.controller.sdk_target_1, false, "require_web_v1").await
}

async fn exercise_rollout(rollout: TargetRollout, records: bool, mode: &str) -> Result<()> {
    let dir = tempfile::tempdir()?;
    run_rollout(dir.path(), rollout, records, mode).await
}

async fn run_rollout(
    root: &std::path::Path,
    rollout: TargetRollout,
    records: bool,
    mode: &str,
) -> Result<()> {
    let (p, _auth) = fixture(root, rollout, records).await?;
    p.db.edit(|d| {
        d.groups.operators.insert("admin@example.com".into());
        Ok(())
    })?;
    // Drain all requests before reopening the same installation in another mode.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    let (stop, done) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        axum::serve(listener, portal::router(p))
            .with_graceful_shutdown(async {
                let _ = done.await;
            })
            .await
    });
    let status = tokio::process::Command::new(
        std::env::var("INFUSER_TEST_NODE").unwrap_or_else(|_| "node".into()),
    )
    .env("INFUSER_TEST_ROOT", root)
    .env(
        "INFUSER_TEST_PUBLISHER",
        env!("CARGO_BIN_EXE_infuser-publisher"),
    )
    .args(["tests/compat_client.mjs", &url, mode])
    .status()
    .await?;
    let _ = stop.send(());
    server.await??;
    anyhow::ensure!(status.success(), "target journey failed");
    Ok(())
}

#[tokio::test]
async fn old_client_versioned_admission_and_durable_game_urls() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (p, _auth) = fixture(dir.path(), TargetRollout::Recommend, true).await?;
    let db = p.db.clone();
    let token = db.edit(|d| Ok(platform::credential(d, "pond", "publish", "Pond")?.1))?;
    let (url, _server) = serve(portal::router(p.clone())).await?;
    let http = reqwest::Client::new();
    let member = |who: &str, method: Method, path: &str| {
        http.request(method, format!("{url}{path}"))
            .header("host", HOST)
            .header("origin", format!("https://{HOST}"))
            .header("cookie", format!("member={who}"))
    };
    let publisher = |method: Method, path: &str| {
        http.request(method, format!("{url}{path}"))
            .header("host", HOST)
            .bearer_auth(&token)
    };
    let manifest = json!({"schema_version":1,"app_id":"pond","title":"Moon Pond","play_modes":["solo"],"solo_runtime":"client_only",
        "cloud_saves":{"groups":[{"id":"campaign","label":"Campaign","files":[{"path":"progress.json","format":"json"},{"path":"world.bin","format":"binary"}]},{"id":"unity","label":"Unity fixture","files":[{"path":"profile.json","format":"json"}]}]}});
    let caps = value(publisher(Method::GET, "/api/publisher/capabilities")).await?;
    assert_eq!(caps["sdk"]["majors"], json!([1]));
    assert_eq!(caps["sdk"]["status"], "preview");
    assert_eq!(caps["sdk_contract"]["status"], "stable");
    assert_eq!(caps["sdk_contract"]["recommended_target"], 1);

    for sdk in [
        json!({"major":9,"api_major":1}),
        json!({"major":1,"api_major":9}),
        json!({"major":1,"api_major":1,"required_capabilities":["unknown.v9"]}),
        json!({"major":1,"api_major":1,"required_capabilities":["peers.webrtc.v1"]}),
    ] {
        let mut m = manifest.clone();
        m["sdk"] = sdk;
        assert_eq!(
            publisher(Method::PUT, "/api/publisher/apps/pond/builds/rejected")
                .json(&json!({"manifest":m}))
                .send()
                .await?
                .status(),
            422
        );
    }
    assert!(!db.read()?.builds.contains_key("pond/rejected"));
    for (build, versioned) in [("old", false), ("new", true)] {
        let mut m = manifest.clone();
        if versioned {
            m["sdk"] =
                json!({"major":1,"api_major":1,"required_capabilities":["identity.v1","saves.v1"]});
        }
        value(
            publisher(
                Method::PUT,
                &format!("/api/publisher/apps/pond/builds/{build}"),
            )
            .json(&json!({"manifest":m,"cross_origin_isolation":versioned})),
        )
        .await?;
        let script = if versioned {
            "/_infuser/sdk/v1.js"
        } else {
            "/_infuser/sdk.js"
        };
        value(
            publisher(
                Method::PUT,
                &format!("/api/publisher/apps/pond/builds/{build}/files/index.html"),
            )
            .body(format!(
                "<!doctype html><script type=module src='{script}'></script>"
            )),
        )
        .await?;
        for path in [
            "Build/game.wasm.br",
            "Build/game.wasm.gz",
            "Build/game.framework.js.br",
            "Build/game.framework.js.gz",
            "Build/game.data.br",
            "Build/game.data.gz",
            "Build/game.wasm.unityweb",
            "Build/game.wasm",
            "infuser-unity.mjs",
            "archive.gz",
        ] {
            value(
                publisher(
                    Method::PUT,
                    &format!("/api/publisher/apps/pond/builds/{build}/files/{path}"),
                )
                .body(if path == "infuser-unity.mjs" {
                    include_str!("../sdk/unity/Assets/Infuser/Web/bridge.mjs")
                } else {
                    "test-asset-bytes"
                }),
            )
            .await?;
        }
        for (path, bytes) in [
            (
                "Build/probe.wasm.gz",
                "H4sIAAAAAAAAA2NILM5lZGBgAADOM0scCAAAAA==",
            ),
            ("Build/probe.wasm.br", "iwOAAGFzbQEAAAAD"),
        ] {
            value(
                publisher(
                    Method::PUT,
                    &format!("/api/publisher/apps/pond/builds/{build}/files/{path}"),
                )
                .body(base64::engine::general_purpose::STANDARD.decode(bytes)?),
            )
            .await?;
        }
    }
    value(publisher(Method::POST, "/api/publisher/apps/pond/builds/old/publish").json(&json!({})))
        .await?;
    // The old JS bytes are intentionally frozen; execute them against this daemon.
    let output = tokio::process::Command::new(
        std::env::var("INFUSER_TEST_NODE").unwrap_or_else(|_| "node".into()),
    )
    .args(["tests/compat_client.mjs", &url])
    .output()
    .await?;
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    for path in [
        "/_infuser/sdk/v1.js",
        "/_infuser/sdk/v1/peers.js",
        "/_infuser/sdk/v1/cloud.js",
    ] {
        let r = http
            .get(format!("{url}{path}"))
            .header("host", HOST)
            .send()
            .await?;
        assert_eq!(r.status(), 200);
        let source = r.text().await?;
        assert!(!source.contains("fetch('/_infuser/'"));
        assert!(!source.contains("import('/_infuser/peers.js')"));
    }
    for path in ["/_infuser/sdk/v2.js", "/_infuser/api/v2/context"] {
        assert_eq!(
            http.get(format!("{url}{path}"))
                .header("host", HOST)
                .send()
                .await?
                .status(),
            404
        );
    }
    let original = value(member("admin", Method::GET, "/api/games/moon-pond")).await?;
    assert_eq!(original["app_id"], "pond");
    assert_eq!(
        http.get(format!("{url}/api/games/moon-pond"))
            .header("host", HOST)
            .send()
            .await?
            .status(),
        401
    );
    // Two identical names reserve distinct stable URLs before either game is uploaded.
    let (a, b) = tokio::join!(
        value(member("user", Method::POST, "/api/my-games").json(&json!({"title":"Moon Pond"}))),
        value(member("user", Method::POST, "/api/my-games").json(&json!({"title":"Moon Pond"})))
    );
    let (a, b) = (a?, b?);
    let data = db.read()?;
    let mut slugs = vec![
        data.game_urls[a["app_id"].as_str().unwrap()].slug.clone(),
        data.game_urls[b["app_id"].as_str().unwrap()].slug.clone(),
    ];
    slugs.sort();
    assert_eq!(slugs, vec!["moon-pond-2", "moon-pond-3"]);
    for name in [
        "admin",
        "g-test",
        "two--dashes",
        "ends-",
        "CAPITAL",
        "123",
        "a-name-that-is-far-too-long",
    ] {
        assert_eq!(
            publisher(Method::PUT, "/api/publisher/apps/pond/slug")
                .json(&json!({"slug":name}))
                .send()
                .await?
                .status(),
            400
        );
    }
    assert_eq!(
        publisher(Method::PUT, "/api/publisher/apps/pond/slug")
            .json(&json!({"slug":"moon-pond-2"}))
            .send()
            .await?
            .status(),
        409
    );
    assert_eq!(
        member("user", Method::PUT, "/api/apps/pond/slug")
            .json(&json!({"slug":"stolen"}))
            .send()
            .await?
            .status(),
        403
    );
    let before =
        value(member("admin", Method::POST, "/api/apps/pond/launch").json(&json!({}))).await?;
    assert!(
        before["url"]
            .as_str()
            .unwrap()
            .starts_with("https://moon-pond--g-")
    );
    let renamed = value(
        publisher(Method::PUT, "/api/publisher/apps/pond/slug").json(&json!({"slug":"night-pond"})),
    )
    .await?;
    assert_eq!(renamed["url"], "https://games.example.com/games/night-pond");
    assert_eq!(
        value(member("admin", Method::GET, "/api/games/moon-pond")).await?["slug"],
        "night-pond"
    );
    // A restart and a legacy catalog rewrite preserve SDK declarations and URL aliases.
    let reopened = platform::Database::open(dir.path())?;
    assert_eq!(reopened.read()?.game_urls["pond"].slug, "night-pond");
    assert!(reopened.read()?.builds["pond/new"].manifest.sdk.is_some());
    {
        let c = db.connection.lock().unwrap();
        let raw: String = c.query_row("SELECT data FROM platform WHERE id=1", [], |r| r.get(0))?;
        let legacy: Value = serde_json::from_str(&raw)?;
        assert!(
            legacy["builds"]["pond/new"]["manifest"]
                .get("sdk")
                .is_none()
        );
        assert!(legacy.get("game_urls").is_none());
        c.execute("UPDATE platform SET data=?1 WHERE id=1", [raw])?;
    }
    assert_eq!(
        platform::Database::open(dir.path())?.read()?.game_urls["pond"].aliases,
        vec!["moon-pond"]
    );
    value(
        publisher(Method::POST, "/api/publisher/apps/pond/builds/new/publish")
            .json(&json!({"listed":false})),
    )
    .await?;
    assert_eq!(
        member("user", Method::GET, "/api/games/moon-pond")
            .send()
            .await?
            .status(),
        404
    );
    let new =
        value(member("admin", Method::POST, "/api/apps/pond/launch").json(&json!({}))).await?;
    let guest =
        value(member("admin", Method::POST, "/api/apps/pond/launch").json(&json!({"guest":true})))
            .await?;
    let guest2 =
        value(member("admin", Method::POST, "/api/apps/pond/launch").json(&json!({"guest":true})))
            .await?;
    assert!(
        new["url"]
            .as_str()
            .unwrap()
            .starts_with("https://night-pond--g-")
    );
    assert_ne!(
        reqwest::Url::parse(before["url"].as_str().unwrap())?.host_str(),
        reqwest::Url::parse(new["url"].as_str().unwrap())?.host_str()
    );
    assert_ne!(
        reqwest::Url::parse(guest["url"].as_str().unwrap())?.host_str(),
        reqwest::Url::parse(guest2["url"].as_str().unwrap())?.host_str()
    );
    if let Ok(node) = std::env::var("INFUSER_UNITY_BROWSER_NODE") {
        let certificate = rcgen::generate_simple_self_signed(vec!["games.example.com".into()])?;
        let cert = dir.path().join("unity-cert.pem");
        let key = dir.path().join("unity-key.pem");
        std::fs::write(&cert, certificate.cert.pem())?;
        std::fs::write(&key, certificate.signing_key.serialize_pem())?;
        let output = tokio::process::Command::new(node)
            .args([
                "tests/unity_web_journey.mjs",
                &url,
                new["url"].as_str().unwrap(),
                guest["url"].as_str().unwrap(),
            ])
            .arg(cert)
            .arg(key)
            .output()
            .await?;
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    // An old exchanged launch still works after the rename and new publication.
    let u = reqwest::Url::parse(before["url"].as_str().unwrap())?;
    let token = u.fragment().unwrap().strip_prefix("infuser=").unwrap();
    let old = |method: Method, path: &str| {
        http.request(method, format!("{url}{path}"))
            .header("host", u.host_str().unwrap())
            .header("origin", format!("https://{}", u.host_str().unwrap()))
            .bearer_auth(token)
    };
    value(old(Method::POST, "/_infuser/session").json(&json!({"token":token}))).await?;
    assert_eq!(old(Method::GET, "/").send().await?.status(), 200);
    // Unity requests encoded filenames directly. Preserve byte ranges and HEAD,
    // retain the existing authentication gate, and do not decode .unityweb twice.
    for (asset, encoding, mime) in [
        ("game.wasm.br", "br", "application/wasm"),
        ("game.wasm.gz", "gzip", "application/wasm"),
        ("game.framework.js.br", "br", "application/javascript"),
        ("game.framework.js.gz", "gzip", "application/javascript"),
        ("game.data.br", "br", "application/octet-stream"),
        ("game.data.gz", "gzip", "application/octet-stream"),
    ] {
        let path = format!("/Build/{asset}");
        let r = old(Method::GET, &path).send().await?;
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["content-encoding"], encoding);
        assert_eq!(r.headers()["content-type"], mime);
        assert_eq!(r.bytes().await?.as_ref(), b"test-asset-bytes");
        let head = old(Method::HEAD, &path).send().await?;
        assert_eq!(head.status(), 200);
        assert_eq!(head.headers()["content-encoding"], encoding);
        assert_eq!(head.headers()["content-length"], "16");
        assert!(head.bytes().await?.is_empty());
        let range = old(Method::GET, &path)
            .header("range", "bytes=0-3")
            .send()
            .await?;
        assert_eq!(range.status(), 206);
        assert_eq!(range.headers()["content-range"], "bytes 0-3/16");
        assert_eq!(range.bytes().await?.as_ref(), b"test");
        assert_eq!(
            http.get(format!("{url}{path}"))
                .header("host", u.host_str().unwrap())
                .send()
                .await?
                .status(),
            401
        );
    }
    for path in [
        "/Build/game.wasm.unityweb",
        "/archive.gz",
        "/Build/game.wasm",
        "/infuser-unity.mjs",
    ] {
        let r = old(Method::GET, path).send().await?;
        assert_eq!(r.status(), 200);
        assert!(!r.headers().contains_key("content-encoding"));
        if path.ends_with(".wasm") {
            assert_eq!(r.headers()["content-type"], "application/wasm");
        }
        if path.ends_with(".mjs") {
            assert!(r.headers()["content-type"].to_str()?.contains("javascript"));
        }
    }
    let negotiated = old(Method::GET, "/Build/game.wasm")
        .header("accept-encoding", "br")
        .send()
        .await?;
    assert_eq!(negotiated.headers()["content-encoding"], "br");
    assert_eq!(negotiated.headers()["content-type"], "application/wasm");
    assert_eq!(
        old(Method::GET, "/Build/missing.wasm.br")
            .send()
            .await?
            .status(),
        404
    );
    assert_eq!(
        old(Method::POST, "/_infuser/api/v1/heartbeat")
            .header("origin", "https://other.example")
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        http.get(format!("{url}/_infuser/api/v1/context"))
            .header("host", "another.games.example.com")
            .bearer_auth(token)
            .send()
            .await?
            .status(),
        401
    );
    assert_eq!(
        old(Method::GET, "/_infuser/api/v9/context")
            .send()
            .await?
            .status(),
        404
    );
    assert_eq!(
        value(old(Method::GET, "/_infuser/context")).await?["build_id"],
        "old"
    );
    // The single-letter slug "g" must not be parsed as the legacy g-ID prefix.
    value(publisher(Method::PUT, "/api/publisher/apps/pond/slug").json(&json!({"slug":"g"})))
        .await?;
    let short =
        value(member("admin", Method::POST, "/api/apps/pond/launch").json(&json!({"guest":true})))
            .await?;
    let short_url = reqwest::Url::parse(short["url"].as_str().unwrap())?;
    let short_token = short_url
        .fragment()
        .unwrap()
        .strip_prefix("infuser=")
        .unwrap();
    let short_call = |method: Method, path: &str| {
        http.request(method, format!("{url}{path}"))
            .header("host", short_url.host_str().unwrap())
            .header(
                "origin",
                format!("https://{}", short_url.host_str().unwrap()),
            )
            .bearer_auth(short_token)
    };
    value(short_call(Method::POST, "/_infuser/session").json(&json!({"token":short_token})))
        .await?;
    assert_eq!(short_call(Method::GET, "/").send().await?.status(), 200);
    value(publisher(Method::DELETE, "/api/publisher/apps/pond")).await?;
    assert_eq!(
        member("admin", Method::GET, "/api/games/night-pond")
            .send()
            .await?
            .status(),
        404
    );
    assert_eq!(
        infuser::game_urls::resolve(&db.read()?, "moon-pond"),
        Some("pond")
    );
    // Existing-project onboarding: the user supplies no title; the agent claims
    // its one-use connection and publishes the project's actual name and SDK.
    let setup = value(member("user", Method::POST, "/api/my-games").json(&json!({}))).await?;
    assert_eq!(setup["recommended_sdk_target"].as_u64(), Some(1));
    let app = setup["app_id"].as_str().unwrap();
    assert!(
        setup["supported_engines"]
            .as_array()
            .is_some_and(|engines| !engines.is_empty())
    );
    assert!(setup["title"].is_null());
    assert!(setup["slug"].is_null());
    assert!(!db.read()?.game_urls.contains_key(app));
    let code = setup["setup_code"]
        .as_str()
        .unwrap()
        .strip_prefix("infuser_setup_")
        .unwrap();
    let claim = || {
        http.post(format!("{url}/api/publisher/claim"))
            .header("host", HOST)
            .json(&json!({"token":code,"app_id":app}))
    };
    let connection = value(claim()).await?;
    assert_eq!(claim().send().await?.status(), 401);
    let agent = |method: Method, path: &str| {
        http.request(method, format!("{url}/api/publisher/apps/{app}{path}"))
            .header("host", HOST)
            .bearer_auth(connection["token"].as_str().unwrap())
    };
    for build in ["first", "update"] {
        value(agent(Method::PUT,&format!("/builds/{build}")).json(&json!({"manifest":{"schema_version":1,"app_id":app,"title":"Lantern Woods","play_modes":["solo"],"solo_runtime":"client_only","sdk":{"major":1,"api_major":1,"required_capabilities":["identity.v1"]}}}))).await?;
        value(agent(Method::PUT,&format!("/builds/{build}/files/index.html")).body("<!doctype html><title>Lantern Woods</title><script type=module src='/_infuser/sdk/v1.js'></script>")).await?;
        let published =
            value(agent(Method::POST, &format!("/builds/{build}/publish")).json(&json!({})))
                .await?;
        assert_eq!(published["slug"], "lantern-woods");
        assert_eq!(published["app_id"], app);
    }
    let library = value(member("user", Method::GET, "/api/library")).await?;
    let games: Vec<_> = library["apps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|game| game["id"] == app)
        .collect();
    assert_eq!(games.len(), 1);
    assert_eq!(games[0]["title"], "Lantern Woods");
    assert_eq!(games[0]["build"], "update");
    assert_eq!(games[0]["sdk_level"], "Preview v1");
    let update = &games[0]["sdk_update"];
    assert_eq!(update["from"], "Preview v1");
    assert_eq!(update["status"], "available");
    assert_eq!(update["current"], "1.0");
    assert_eq!(update["guide"], "preview-v1-to-10");

    let other = value(member("admin", Method::GET, "/api/library")).await?;
    let card = other["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|game| game["id"] == app)
        .unwrap();
    assert!(card.get("sdk_update").is_none());
    assert_eq!(card["sdk_level"], "Preview v1");
    Ok(())
}
