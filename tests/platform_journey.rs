use anyhow::Result;
use axum::{
    Router,
    http::{HeaderMap, StatusCode},
    routing::get,
};
use infuser::{config::Config, controller::Controller, docker::Docker, platform, portal};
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
#[tokio::test]
async fn publish_play_save_guest_react_update_and_revoke() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let auth = Router::new().route(
        "/oauth2/auth",
        get(|h: HeaderMap| async move {
            let email = match h
                .get("cookie")
                .and_then(|v| v.to_str().ok())
                .and_then(|cookies| {
                    cookies
                        .split(';')
                        .map(str::trim)
                        .find(|cookie| cookie.starts_with("member="))
                }) {
                Some("member=admin") => "admin@example.com",
                Some("member=user") => "user@example.com",
                Some("member=outsider") => "outsider@example.com",
                _ => {
                    return (
                        StatusCode::UNAUTHORIZED,
                        [
                            ("X-Auth-Request-Email", ""),
                            ("X-Auth-Request-User", ""),
                            ("Set-Cookie", ""),
                        ],
                    );
                }
            };
            (
                StatusCode::ACCEPTED,
                [
                    ("X-Auth-Request-Email", email),
                    ("X-Auth-Request-User", email),
                    (
                        "Set-Cookie",
                        "__Host-infuser_session=refreshed; Secure; HttpOnly; Path=/",
                    ),
                ],
            )
        }),
    );
    let (auth_url, _auth) = serve(auth).await?;
    let cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\nauth_url={:?}\ndisk_reserve_mb=64",
        dir.path().display().to_string(),
        format!("{auth_url}/oauth2/auth")
    ))?;
    platform::member(&cfg, "admin@example.com", "Admin", true, true)?;
    platform::member(&cfg, "user@example.com", "User", false, true)?;
    let controller = Arc::new(Controller::open(
        cfg.clone(),
        Arc::new(Docker {
            settings: cfg.controller.clone(),
        }),
    )?);
    let p = portal::Platform::open(controller)?;
    let db = p.db.clone();
    let (url, _server) = serve(portal::router(p)).await?;
    let http = reqwest::Client::new();
    let admin = |method: reqwest::Method, path: &str| {
        http.request(method, format!("{url}{path}"))
            .header("host", HOST)
            .header("cookie", "member=admin")
            .header("origin", format!("https://{HOST}"))
    };
    let user = |method: reqwest::Method, path: &str| {
        http.request(method, format!("{url}{path}"))
            .header("host", HOST)
            .header("cookie", "member=user")
            .header("origin", format!("https://{HOST}"))
    };
    assert_eq!(
        http.get(format!("{url}/api/me"))
            .header("host", HOST)
            .header("X-Auth-Request-Email", "admin@example.com")
            .header("X-Auth-Request-User", "admin@example.com")
            .header("X-Infuser-Verified-Profile", "admin@example.com")
            .header("X-Infuser-Verified-Email", "admin@example.com")
            .send()
            .await?
            .status(),
        401
    );
    let refreshed = admin(reqwest::Method::GET, "/api/me").send().await?;
    assert_eq!(refreshed.status(), 200);
    assert!(
        refreshed.headers()["set-cookie"]
            .to_str()?
            .contains("__Host-infuser_session=refreshed"),
        "Google session refresh cookie was lost"
    );
    assert_eq!(
        http.get(format!("{url}/api/me"))
            .header("host", HOST)
            .header("cookie", "member=outsider")
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        user(reqwest::Method::GET, "/api/admin/members")
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        user(reqwest::Method::GET, "/api/admin/peer-health")
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        admin(reqwest::Method::GET, "/api/admin/peer-health")
            .send()
            .await?
            .status(),
        200
    );
    let owned: Value = user(reqwest::Method::POST, "/api/my-games")
        .json(&json!({"title":"My star adventure"}))
        .send()
        .await?
        .json()
        .await?;
    assert!(
        owned["app_id"]
            .as_str()
            .unwrap()
            .starts_with("game-my-star-adventure-")
    );
    assert!(
        owned["token"].is_null(),
        "the user should receive only a one-time setup code"
    );
    assert!(
        owned["tag_catalog"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == "puzzle")
    );
    assert_eq!(owned["title"], "My star adventure");
    assert_eq!(owned["slug"], "my-star-adventure");
    let lifetime = owned["expires_at"].as_u64().unwrap() - infuser::controller::now();
    assert!((10790..=10800).contains(&lifetime));
    let app_id = owned["app_id"].as_str().unwrap().to_string();
    let setup_token = owned["setup_code"]
        .as_str()
        .unwrap()
        .strip_prefix("infuser_setup_")
        .unwrap()
        .to_string();
    let claim = || {
        http.post(format!("{url}/api/publisher/claim"))
            .header("host", HOST)
            .json(&json!({"token":setup_token,"app_id":app_id}))
    };
    let owned: Value = claim().send().await?.json().await?;
    let replay = claim().send().await?;
    assert_eq!(replay.status(), 401, "setup code was reusable");
    let replay: Value = replay.json().await?;
    assert_eq!(replay["code"], "already_used");
    let replay_message = replay["error"].as_str().unwrap();
    assert!(replay_message.contains(&app_id), "{replay_message}");
    assert!(
        replay_message.contains("other project directories"),
        "{replay_message}"
    );
    assert!(replay_message.contains("same game"), "{replay_message}");
    assert!(replay_message.contains("Refresh code"), "{replay_message}");
    assert!(!replay_message.contains(&setup_token));
    let mismatched = http
        .post(format!("{url}/api/publisher/claim"))
        .header("host", HOST)
        .json(&json!({"token": setup_token, "app_id": "other-game"}))
        .send()
        .await?;
    assert_eq!(mismatched.status(), 401);
    let mismatched: Value = mismatched.json().await?;
    assert_eq!(mismatched["code"], "already_used");
    assert!(mismatched["error"].as_str().unwrap().contains(&app_id));
    let sqlite = rusqlite::Connection::open(dir.path().join("platform.sqlite"))?;
    sqlite.busy_timeout(std::time::Duration::from_secs(5))?;
    let columns: Vec<String> = sqlite
        .prepare("PRAGMA table_info(setup_claim_tombstones)")?
        .query_map([], |row| row.get(1))?
        .collect::<rusqlite::Result<_>>()?;
    assert_eq!(columns, ["token_hash", "app", "consumed"]);
    let (stored_hash, stored_app): (String, String) = sqlite.query_row(
        "SELECT token_hash, app FROM setup_claim_tombstones",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(stored_hash, platform::hash(&setup_token));
    assert_eq!(stored_app, app_id);
    assert_ne!(stored_hash, setup_token);
    let renewed: Value = user(
        reqwest::Method::POST,
        &format!("/api/my-games/{app_id}/setup"),
    )
    .send()
    .await?
    .json()
    .await?;
    assert_eq!(renewed["title"], "My star adventure");
    assert_eq!(renewed["slug"], "my-star-adventure");
    let lifetime = renewed["expires_at"].as_u64().unwrap() - infuser::controller::now();
    assert!((10790..=10800).contains(&lifetime));
    let expired = renewed["setup_code"]
        .as_str()
        .unwrap()
        .strip_prefix("infuser_setup_")
        .unwrap()
        .to_string();
    db.edit(|d| {
        d.setup_claims
            .get_mut(&platform::hash(&expired))
            .unwrap()
            .expires = infuser::controller::now() - 1;
        Ok(())
    })?;
    let expired_claim = http
        .post(format!("{url}/api/publisher/claim"))
        .header("host", HOST)
        .json(&json!({"token": expired}))
        .send()
        .await?;
    assert_eq!(expired_claim.status(), 410);
    let expired_claim: Value = expired_claim.json().await?;
    assert_eq!(expired_claim["code"], "expired");
    assert!(
        expired_claim["error"]
            .as_str()
            .unwrap()
            .contains("setup code expired")
    );
    let expired_rows: i64 = sqlite.query_row(
        "SELECT COUNT(*) FROM setup_claim_tombstones WHERE token_hash=?1",
        [platform::hash(&expired)],
        |row| row.get(0),
    )?;
    assert_eq!(expired_rows, 0, "an expired code is not a consumed code");
    let invalid = http
        .post(format!("{url}/api/publisher/claim"))
        .header("host", HOST)
        .json(&json!({"token": "ab".repeat(32)}))
        .send()
        .await?;
    assert_eq!(invalid.status(), 401);
    let invalid: Value = invalid.json().await?;
    assert_eq!(invalid["code"], "invalid");
    assert_eq!(invalid["error"], "setup code is invalid");
    let short = http
        .post(format!("{url}/api/publisher/claim"))
        .header("host", HOST)
        .json(&json!({"token": "nope"}))
        .send()
        .await?;
    assert_eq!(short.status(), 401);
    assert_eq!(short.json::<Value>().await?["code"], "invalid");
    let rows_before: i64 =
        sqlite.query_row("SELECT COUNT(*) FROM setup_claim_tombstones", [], |row| {
            row.get(0)
        })?;
    assert_eq!(rows_before, 1);
    let still_kept = infuser::controller::now() - platform::SETUP_TOMBSTONE_SECONDS + 86_400;
    sqlite.execute(
        "UPDATE setup_claim_tombstones SET consumed=?1",
        [still_kept as i64],
    )?;
    let kept = claim().send().await?;
    assert_eq!(kept.status(), 401);
    assert_eq!(kept.json::<Value>().await?["code"], "already_used");
    let forgotten_at = infuser::controller::now() - platform::SETUP_TOMBSTONE_SECONDS - 86_400;
    sqlite.execute(
        "UPDATE setup_claim_tombstones SET consumed=?1",
        [forgotten_at as i64],
    )?;
    let forgotten = claim().send().await?;
    assert_eq!(forgotten.status(), 401);
    let forgotten: Value = forgotten.json().await?;
    assert_eq!(forgotten["code"], "invalid");
    let rows_after: i64 =
        sqlite.query_row("SELECT COUNT(*) FROM setup_claim_tombstones", [], |row| {
            row.get(0)
        })?;
    assert_eq!(rows_after, 0, "tombstones past 30 days are pruned");
    drop(sqlite);
    assert_eq!(
        http.get(format!("{url}/api/publisher/capabilities"))
            .header("host", HOST)
            .bearer_auth(owned["token"].as_str().unwrap())
            .send()
            .await?
            .status(),
        200
    );
    let connection: Value = admin(reqwest::Method::POST, "/api/admin/credentials")
        .json(&json!({"app":"moon","label":"Journey publisher"}))
        .send()
        .await?
        .json()
        .await?;
    let token = connection["token"].as_str().unwrap();
    let publisher = |method: reqwest::Method, path: &str| {
        http.request(method, format!("{url}{path}"))
            .header("host", HOST)
            .bearer_auth(token)
    };
    let build = json!({"manifest":{"schema_version":1,"app_id":"moon","title":"Moon","tags":["puzzle","3d"],"play_modes":["solo"],"solo_runtime":"client_only","multiplayer":null},"server":null,"spa":true,"cross_origin_isolation":true});
    assert_eq!(
        publisher(
            reqwest::Method::PUT,
            "/api/publisher/apps/another/builds/b-one"
        )
        .json(&build)
        .send()
        .await?
        .status(),
        401
    );
    assert_eq!(
        publisher(
            reqwest::Method::PUT,
            "/api/publisher/apps/moon/builds/b-one"
        )
        .json(&build)
        .send()
        .await?
        .status(),
        200
    );
    let index = "<!doctype html><title>Moon v1</title><script type=module src=\"/_infuser/sdk.js\"></script>";
    for (path, bytes) in [
        ("index.html", index.as_bytes()),
        ("game.wasm", b"\0asm\x01\0\0\0".as_slice()),
    ] {
        assert_eq!(
            publisher(
                reqwest::Method::PUT,
                &format!("/api/publisher/apps/moon/builds/b-one/files/{path}")
            )
            .body(bytes.to_vec())
            .send()
            .await?
            .status(),
            200
        );
    }
    assert_eq!(
        publisher(
            reqwest::Method::POST,
            "/api/publisher/apps/moon/builds/b-one/publish"
        )
        .json(&json!({"listed":false}))
        .send()
        .await?
        .status(),
        200
    );
    let list: Value = user(reqwest::Method::GET, "/api/library")
        .send()
        .await?
        .json()
        .await?;
    assert!(
        list["apps"].as_array().unwrap().is_empty(),
        "preview leaked to user"
    );
    assert_eq!(
        user(reqwest::Method::POST, "/api/apps/moon/launch")
            .json(&json!({"mode":"solo"}))
            .send()
            .await?
            .status(),
        404
    );
    assert_eq!(
        publisher(
            reqwest::Method::POST,
            "/api/publisher/apps/moon/builds/b-one/publish"
        )
        .send()
        .await?
        .status(),
        200
    );
    assert_eq!(
        publisher(
            reqwest::Method::PUT,
            "/api/publisher/apps/moon/builds/b-one/files/index.html"
        )
        .body("overwrite")
        .send()
        .await?
        .status(),
        409
    );
    let list: Value = user(reqwest::Method::GET, "/api/library")
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(list["apps"][0]["title"], "Moon");
    assert_eq!(list["apps"][0]["author"]["name"], "Admin");
    assert!(list["apps"][0]["author"]["avatar"].is_null());
    admin(reqwest::Method::PUT, "/api/profile")
        .json(&json!({"avatar":"circuit-fox"}))
        .send()
        .await?
        .error_for_status()?;
    let updated: Value = user(reqwest::Method::GET, "/api/library")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(updated["apps"][0]["author"]["avatar"], "circuit-fox");
    assert_eq!(
        list["apps"][0]["author"]["id"],
        platform::hash("admin@example.com")
    );
    assert!(list["apps"][0]["author"].get("email").is_none());
    assert_eq!(list["apps"][0]["tags"], json!(["puzzle", "3d"]));
    assert_eq!(
        user(reqwest::Method::PUT, "/api/apps/moon/tags")
            .json(&json!({"tags":["racing"]}))
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        user(reqwest::Method::POST, "/api/my-games/moon/setup")
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        admin(reqwest::Method::PUT, "/api/apps/moon/tags")
            .json(&json!({"tags":["Chill","Puzzle"]}))
            .send()
            .await?
            .status(),
        200
    );
    assert_eq!(
        user(reqwest::Method::POST, "/api/apps/moon/launch")
            .header("origin", "https://evil.example")
            .json(&json!({"mode":"solo"}))
            .send()
            .await?
            .status(),
        403
    );
    let mut sessions = vec![];
    for guest in [false, true, true] {
        let launch: Value = user(reqwest::Method::POST, "/api/apps/moon/launch")
            .json(&json!({"guest":guest}))
            .send()
            .await?
            .json()
            .await?;
        let link = reqwest::Url::parse(launch["url"].as_str().unwrap())?;
        let game_host = link.host_str().unwrap().to_string();
        let ticket = link
            .fragment()
            .unwrap()
            .strip_prefix("infuser=")
            .unwrap()
            .to_string();
        let exchange = || {
            http.post(format!("{url}/_infuser/session"))
                .header("host", &game_host)
                .header("origin", format!("https://{game_host}"))
                .json(&json!({"token":ticket}))
        };
        let r = exchange().send().await?;
        assert_eq!(r.status(), 200);
        assert!(
            r.headers()["set-cookie"]
                .to_str()?
                .contains("Secure; HttpOnly; SameSite=Strict; Path=/; Max-Age=2592000")
        );
        assert_eq!(
            exchange().send().await?.status(),
            401,
            "launch token reused"
        );
        sessions.push((game_host, ticket));
    }
    user(reqwest::Method::PUT, "/api/profile")
        .json(&json!({"avatar":"moss-knight"}))
        .send()
        .await?
        .error_for_status()?;
    let member_host = &sessions[0].0;
    db.edit(|d| {
        let member = d
            .launches
            .values_mut()
            .find(|l| &l.host == member_host)
            .unwrap();
        member.seen = infuser::controller::now() - 600;
        member.expires = member.seen + 300;
        Ok(())
    })?;
    let sleeping: Value = user(reqwest::Method::GET, "/api/library")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let moon = sleeping["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|app| app["id"] == "moon")
        .unwrap();
    assert!(
        moon["players"]
            .as_array()
            .unwrap()
            .iter()
            .all(|player| player["guest"] == true)
    );
    http.post(format!("{url}/_infuser/api/v1/heartbeat"))
        .header("host", member_host)
        .header("origin", format!("https://{member_host}"))
        .bearer_auth(&sessions[0].1)
        .send()
        .await?
        .error_for_status()?;
    let playing: Value = user(reqwest::Method::GET, "/api/library")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let players = playing["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|app| app["id"] == "moon")
        .unwrap()["players"]
        .as_array()
        .unwrap();
    assert_eq!(players.len(), 3);
    assert!(players.iter().all(|player| {
        if player["guest"] == true {
            player["player_id"].as_str().unwrap().starts_with("guest-")
                && player["player_id"] != player["id"]
        } else {
            player["player_id"] == player["id"]
        }
    }));
    let player_ids: std::collections::BTreeSet<_> = players
        .iter()
        .map(|player| player["player_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        player_ids.len(),
        3,
        "each guest has a distinct join identity"
    );
    assert_eq!(
        players
            .iter()
            .filter(|player| player["guest"] == true)
            .count(),
        2
    );
    assert!(
        players
            .iter()
            .all(|player| { player["avatar"] == "moss-knight" && player.get("email").is_none() })
    );
    assert_ne!(sessions[0].0, sessions[1].0);
    assert_ne!(sessions[1].0, sessions[2].0);
    let game = |n: usize, method: reqwest::Method, path: &str| {
        http.request(method, format!("{url}{path}"))
            .header("host", &sessions[n].0)
            .bearer_auth(&sessions[n].1)
            .header("origin", format!("https://{}", sessions[n].0))
    };
    let browser = std::env::var("INFUSER_DIAGNOSTICS_BROWSER_NODE").ok();
    if let Some(node) = &browser {
        let outcome = tokio::process::Command::new(node)
            .arg("tests/diagnostics_browser.mjs")
            .args([&url, &sessions[0].0, &sessions[0].1])
            .status()
            .await?;
        anyhow::ensure!(outcome.success(), "diagnostics browser journey failed");
    }
    // Follow a real launch across a browser retry, scoped publisher read and operator CLI.
    let ctx: Value = game(0, reqwest::Method::GET, "/_infuser/context")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let previews = format!("/api/game-chat/{}", ctx["chat_launch"].as_str().unwrap());
    let baseline: Value = user(reqwest::Method::GET, &previews)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(baseline["messages"], json!([]));
    db.chat_send(
        "admin@example.com",
        "game-chat-preview-1",
        "Hello from the Library",
    )?;
    db.chat_send("user@example.com", "game-chat-preview-2", "My own message")?;
    let since = format!("{previews}?after={}", baseline["cursor"]);
    let arrivals: Value = user(reqwest::Method::GET, &since)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(
        arrivals["messages"],
        json!([{"author":"Admin","text":"Hello from the Library"}])
    );
    assert_eq!(
        admin(reqwest::Method::GET, &since).send().await?.status(),
        403
    );
    assert!(
        !game(0, reqwest::Method::GET, &since)
            .send()
            .await?
            .status()
            .is_success()
    );
    let guest: Value = game(1, reqwest::Method::GET, "/_infuser/context")
        .send()
        .await?
        .json()
        .await?;
    assert!(guest["chat_launch"].is_null());
    assert_eq!(guest["name"], "Guest 1");
    let second_guest: Value = game(2, reqwest::Method::GET, "/_infuser/api/v1/context")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(second_guest["name"], "Guest 2");
    let snapshot: Value = game(1, reqwest::Method::GET, "/_infuser/api/v1/presence/v1")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    for player in [&guest, &second_guest] {
        assert!(
            snapshot["players"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["player_id"] == player["player_id"]
                    && entry["name"] == player["name"]
                    && entry["guest"] == true
                    && entry["avatar"].is_null())
        );
    }
    assert_eq!(ctx["capabilities"]["device_settings"]["max_bytes"], 8192);
    assert!(
        ctx["capabilities"]["sdk"]["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|cap| cap == "device_settings.v1")
    );
    assert_eq!(guest["capabilities"]["device_settings"]["version"], 1);
    db.edit(|d| {
        d.members
            .get_mut("user@example.com")
            .unwrap()
            .limited_communication = true;
        Ok(())
    })?;
    assert_eq!(
        user(reqwest::Method::GET, &since).send().await?.status(),
        403
    );
    db.edit(|d| {
        d.members
            .get_mut("user@example.com")
            .unwrap()
            .limited_communication = false;
        Ok(())
    })?;
    if let Ok(node) = std::env::var("INFUSER_GAME_CHAT_BROWSER_NODE") {
        let outcome = tokio::process::Command::new(node)
            .arg("tests/game_chat_browser.mjs")
            .args([&url, HOST, &sessions[0].0, &sessions[0].1])
            .status()
            .await?;
        anyhow::ensure!(outcome.success(), "game chat browser journey failed");
    }
    let at = infuser::timeline::ms();
    let mut diagnostic = json!({"scope":ctx["diagnostic_launch"],"events":[
        {"page":"deadbeef0001","seq":1,"at":at,"src":"game","kind":"js.error","data":{"class":"TypeError","message":"fixture failed at https://example.com/?token=private-fixture","file":"fixture.js","frames":["fixture.js:17:3","/game/private.js?key=value:2:9"],"fingerprint":"deadbea7","line":17}},
        {"page":"deadbeef0001","seq":2,"at":at,"src":"player","kind":"op","data":{"name":"game.load","outcome":"fail","reason":"error:CompileError","stage":"engine","room":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}},
        {"page":"deadbeef0001","seq":3,"at":at,"src":"game","kind":"mp.connected","data":{}}
    ]});
    // A replayed older batch must never reduce the folded occurrence count.
    for count in [1, 5, 3] {
        diagnostic["events"][0]["data"]["count"] = count.into();
        game(0, reqwest::Method::POST, "/_infuser/telemetry")
            .json(&diagnostic)
            .send()
            .await?
            .error_for_status()?;
    }
    assert_eq!(
        game(1, reqwest::Method::POST, "/_infuser/telemetry")
            .json(&diagnostic)
            .send()
            .await?
            .status(),
        409
    );
    assert_eq!(
        publisher(
            reqwest::Method::GET,
            "/api/publisher/apps/other/diagnostic-events"
        )
        .send()
        .await?
        .status(),
        401
    );
    let batch: Value = publisher(
        reqwest::Method::GET,
        "/api/publisher/apps/moon/diagnostic-events",
    )
    .send()
    .await?
    .error_for_status()?
    .json()
    .await?;
    let events = batch["events"].as_array().unwrap();
    let matching: Vec<_> = events
        .iter()
        .filter(|e| {
            e["kind"] == "js.error"
                && e["data"]["line"] == 17
                && e["data"]["fingerprint"] == "deadbea7"
        })
        .collect();
    assert_eq!(matching.len(), 1);
    let e = matching[0];
    assert_eq!(e["data"]["count"], 5);
    assert_eq!(e["data"]["file"], "fixture.js");
    assert_eq!(e["data"]["frames"], json!(["fixture.js:17:3"]));
    assert!(
        events
            .iter()
            .any(|e| e["kind"] == "op" && e["data"]["stage"] == "engine")
    );
    assert!(!events.iter().any(|e| e["kind"] == "mp.connected"));
    assert!(e.get("profile").is_none() && e["data"].get("message").is_none());
    assert!(
        events
            .iter()
            .any(|l| l["kind"] == "launch.create" && l["launch"] == e["launch"])
    );
    let config_path = dir.path().join("local.toml");
    std::fs::write(
        &config_path,
        format!(
            "[controller]\nstate_dir={:?}",
            dir.path().display().to_string()
        ),
    )?;
    let logs = std::process::Command::new(env!("CARGO_BIN_EXE_infuser"))
        .arg("logs")
        .arg(&config_path)
        .args(["--profile", "User", "--game", "moon", "--jsonl"])
        .output()?;
    anyhow::ensure!(
        logs.status.success(),
        "{}",
        String::from_utf8_lossy(&logs.stderr)
    );
    let lines = String::from_utf8(logs.stdout)?;
    if browser.is_some() {
        assert!(!lines.contains("Browser fixture crash") && lines.contains("page.freeze"));
    }
    assert!(!lines.contains("fixture failed") && !lines.contains("private-fixture"));
    let query = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_infuser"))
            .arg("logs")
            .arg(&config_path)
            .args(args)
            .output()
    };
    for (flag, expected) in [("--game", "unknown game"), ("--profile", "unknown profile")] {
        let bad = query(&[flag, "does-not-exist"])?;
        assert!(!bad.status.success() && String::from_utf8_lossy(&bad.stderr).contains(expected));
    }
    let incident = query(&[
        "incident",
        "--profile",
        "User",
        "--at",
        &at.to_string(),
        "--window",
        "1m",
        "--json",
    ])?;
    let rows: Vec<Value> = serde_json::from_slice(&incident.stdout)?;
    assert!(
        rows.iter()
            .any(|e| e["kind"] == "operation.failure" && e["data"]["stage"] == "engine")
    );
    assert!(
        !String::from_utf8_lossy(&incident.stdout).contains("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
    );
    let empty = query(&["--profile", "User", "--kind", "no.such.event"])?;
    assert!(
        empty.status.success()
            && String::from_utf8_lossy(&empty.stdout).contains("no events for User")
    );
    let filtered = query(&[
        "--game", "moon", "--kind", "js.*", "--source", "client", "--level", "error", "--json",
    ])?;
    let events: Vec<Value> = serde_json::from_slice(&filtered.stdout)?;
    assert!(
        events
            .iter()
            .any(|e| e["data"]["fingerprint"] == "deadbea7")
    );
    db.edit(|d| {
        d.presence.remove("user@example.com");
        Ok(())
    })?;
    assert_eq!(
        game(1, reqwest::Method::POST, "/_infuser/heartbeat")
            .send()
            .await?
            .status(),
        200
    );
    assert!(
        !db.read()?.presence.contains_key("user@example.com"),
        "a guest is not the account owner's presence"
    );
    assert_eq!(
        game(0, reqwest::Method::POST, "/_infuser/heartbeat")
            .send()
            .await?
            .status(),
        200
    );
    assert!(
        db.read()?.presence.contains_key("user@example.com"),
        "playing with the Library closed should still count as online"
    );
    let page = game(0, reqwest::Method::GET, "/").send().await?;
    assert_eq!(page.status(), 200);
    assert_eq!(
        page.headers()["cross-origin-embedder-policy"],
        "require-corp"
    );
    assert!(page.text().await?.contains("Moon v1"));
    let player = game(0, reqwest::Method::GET, "/_infuser/play")
        .send()
        .await?;
    assert_eq!(player.status(), 200);
    assert_eq!(
        player.headers()["cross-origin-embedder-policy"],
        "require-corp"
    );
    assert!(
        player.headers()["content-security-policy"]
            .to_str()?
            .contains("frame-src 'self'")
            && player.headers()["content-security-policy"]
                .to_str()?
                .contains("/device-settings")
    );
    let relay = http
        .get(format!("{url}/device-settings"))
        .header("host", HOST)
        .send()
        .await?;
    assert_eq!(relay.status(), 200);
    assert_eq!(relay.headers()["cross-origin-resource-policy"], "same-site");
    assert!(
        relay.headers()["content-security-policy"]
            .to_str()?
            .contains("connect-src 'none'")
    );
    assert!(relay.text().await?.contains("/assets/device-settings.js"));
    // No member cookie and no bearer token: guests embed this page from a game origin.
    for path in [
        "/device-settings",
        "/assets/device-settings.js",
        "/assets/device-store.js",
    ] {
        let open = http
            .get(format!("{url}{path}"))
            .header("host", HOST)
            .send()
            .await?;
        assert_eq!(open.status(), 200, "{path} loads without a library session");
    }
    assert_eq!(
        http.get(format!("{url}/api/me"))
            .header("host", HOST)
            .send()
            .await?
            .status(),
        401
    );
    assert!(player.text().await?.contains("<iframe"));
    assert_eq!(
        http.get(format!("{url}/_infuser/play"))
            .header("host", &sessions[0].0)
            .send()
            .await?
            .status(),
        401
    );
    let wasm = game(0, reqwest::Method::GET, "/game.wasm").send().await?;
    assert_eq!(wasm.headers()["content-type"], "application/wasm");
    let range = game(0, reqwest::Method::GET, "/game.wasm")
        .header("range", "bytes=0-3")
        .send()
        .await?;
    assert_eq!(range.status(), 206);
    assert_eq!(range.bytes().await?.len(), 4);
    assert_eq!(
        game(0, reqwest::Method::GET, "/missing.wasm")
            .header("accept", "text/html")
            .send()
            .await?
            .status(),
        404
    );
    assert_eq!(
        game(0, reqwest::Method::GET, "/level/two")
            .header("accept", "text/html")
            .send()
            .await?
            .status(),
        200
    );
    assert_eq!(
        http.get(format!("{url}/_infuser/context"))
            .bearer_auth(&sessions[0].1)
            .header("host", &sessions[1].0)
            .send()
            .await?
            .status(),
        401
    );
    let s: Value = game(0, reqwest::Method::PUT, "/_infuser/saves/progress")
        .json(&json!({"version":0,"data":{"stars":7}}))
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(s["version"], 1);
    assert_eq!(
        game(0, reqwest::Method::PUT, "/_infuser/saves/progress")
            .json(&json!({"version":0,"data":{"stars":0}}))
            .send()
            .await?
            .status(),
        409
    );
    let guest_save: Value = game(1, reqwest::Method::GET, "/_infuser/saves/progress")
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(guest_save["version"], 0);
    assert!(guest_save["data"].is_null());
    game(1, reqwest::Method::PUT, "/_infuser/saves/progress")
        .json(&json!({"version":0,"data":{"stars":99}}))
        .send()
        .await?;
    let personal: Value = game(0, reqwest::Method::GET, "/_infuser/saves/progress")
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(personal["data"]["stars"], 7);
    assert_eq!(
        user(reqwest::Method::PUT, "/api/apps/moon/reaction")
            .json(&json!({"emoji":"🚀","text":"I loved the stars!"}))
            .send()
            .await?
            .status(),
        200
    );
    let list: Value = admin(reqwest::Method::GET, "/api/library")
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(
        list["apps"][0]["reactions"][0]["text"],
        "I loved the stars!"
    );
    let vote_path = format!(
        "/api/apps/moon/updates/{}/reaction",
        list["apps"][0]["update_id"].as_str().unwrap()
    );
    for emoji in ["⭐", "👍", "👍"] {
        assert_eq!(
            user(reqwest::Method::PUT, &vote_path)
                .json(&json!({"emoji":emoji}))
                .send()
                .await?
                .status(),
            200
        );
    }
    assert_eq!(
        admin(reqwest::Method::PUT, &vote_path)
            .json(&json!({"emoji":"👍"}))
            .send()
            .await?
            .status(),
        200
    );
    for bad in [json!({"emoji":"no"}), json!({"emoji":"⭐","text":"a note"})] {
        assert!(
            user(reqwest::Method::PUT, &vote_path)
                .json(&bad)
                .send()
                .await?
                .status()
                .is_client_error()
        );
    }
    let voted: Value = user(reqwest::Method::GET, "/api/library")
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(
        voted["apps"][0]["update_reactions"],
        json!({"counts":{"👍":2},"mine":"👍"})
    );
    assert_eq!(
        voted["apps"][0]["reactions"][0]["text"],
        "I loved the stars!"
    );
    assert_eq!(voted["apps"][0]["reactions"][0]["emoji"], "🚀");
    // A new static build does not swap assets underneath existing players.
    publisher(
        reqwest::Method::PUT,
        "/api/publisher/apps/moon/builds/b-two",
    )
    .json(&build)
    .send()
    .await?;
    publisher(
        reqwest::Method::PUT,
        "/api/publisher/apps/moon/builds/b-two/files/index.html",
    )
    .body(index.replace("v1", "v2"))
    .send()
    .await?;
    assert_eq!(
        publisher(
            reqwest::Method::POST,
            "/api/publisher/apps/moon/builds/b-two/publish"
        )
        .send()
        .await?
        .status(),
        200
    );
    assert!(
        game(0, reqwest::Method::GET, "/")
            .send()
            .await?
            .text()
            .await?
            .contains("Moon v1")
    );
    let updated: Value = user(reqwest::Method::POST, "/api/apps/moon/launch")
        .json(&json!({"mode":"solo"}))
        .send()
        .await?
        .json()
        .await?;
    let updated_url = reqwest::Url::parse(updated["url"].as_str().unwrap())?;
    let tags: Value = user(reqwest::Method::GET, "/api/library")
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(
        user(reqwest::Method::PUT, &vote_path)
            .json(&json!({"emoji":"❤️"}))
            .send()
            .await?
            .status(),
        409
    );
    assert_ne!(tags["apps"][0]["update_id"], list["apps"][0]["update_id"]);
    assert_eq!(
        tags["apps"][0]["update_reactions"],
        json!({"counts":{},"mine":null})
    );
    assert_eq!(
        tags["apps"][0]["tags"],
        json!(["chill", "puzzle"]),
        "publishing erased author-edited tags"
    );
    assert_ne!(
        updated_url.host_str().unwrap(),
        sessions[0].0,
        "new build would overwrite the old build's browser cookie"
    );
    assert_eq!(
        publisher(
            reqwest::Method::DELETE,
            "/api/publisher/apps/moon/builds/b-one"
        )
        .send()
        .await?
        .status(),
        409
    );
    // Sleeping member launches do not consume any of the 32 live-launch slots.
    let asleep = db
        .find_launch(
            &platform::hash(&sessions[0].1),
            &sessions[0].0,
            infuser::controller::now(),
        )?
        .1;
    db.edit(|d| {
        for i in 0..32 {
            let mut row = asleep.clone();
            row.host = format!("idle-{i}.example.test");
            row.seen = infuser::controller::now() - 600;
            row.expires = row.seen + 300;
            d.launches.insert(format!("idle-{i}"), row);
        }
        Ok(())
    })?;
    user(reqwest::Method::POST, "/api/apps/moon/launch")
        .json(&json!({}))
        .send()
        .await?
        .error_for_status()?;
    db.edit(|d| {
        for row in d
            .launches
            .values_mut()
            .filter(|r| r.host.ends_with(".example.test"))
        {
            row.expires = infuser::controller::now() + 300;
        }
        Ok(())
    })?;
    assert_eq!(
        user(reqwest::Method::POST, "/api/apps/moon/launch")
            .json(&json!({}))
            .send()
            .await?
            .status(),
        429
    );
    // Revocation also applies to already-open game hosts and cloud saves.
    platform::member(&cfg, "user@example.com", "User", false, false)?;
    assert_eq!(
        game(0, reqwest::Method::GET, "/_infuser/saves/progress")
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        http.get(format!("{url}/api/publisher/capabilities"))
            .header("host", HOST)
            .bearer_auth(owned["token"].as_str().unwrap())
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        user(reqwest::Method::GET, "/api/library")
            .send()
            .await?
            .status(),
        403
    );
    admin(
        reqwest::Method::DELETE,
        &format!(
            "/api/admin/credentials/{}",
            connection["id"].as_str().unwrap()
        ),
    )
    .send()
    .await?;
    assert_eq!(
        publisher(reqwest::Method::GET, "/api/publisher/capabilities")
            .send()
            .await?
            .status(),
        401
    );
    // A fresh database handle sees durable saves; no in-memory-only success.
    drop(db);
    let db = platform::Database::open(dir.path())?;
    assert_eq!(
        db.save_read(&platform::hash("user@example.com"), "moon", "progress")?
            .1["stars"],
        7
    );
    Ok(())
}

#[tokio::test]
async fn only_authenticated_members_reach_the_ip_admission_helper() -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let dir = tempfile::tempdir()?;
    let socket = dir.path().join("admit.sock");
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let (sent, received) = tokio::sync::oneshot::channel();
    let helper = Running(tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut ip = String::new();
        stream.read_to_string(&mut ip).await.unwrap();
        stream.write_all(b"ok\n").await.unwrap();
        sent.send(ip).unwrap();
    }));
    let auth = Router::new().route(
        "/oauth2/auth",
        get(|h: HeaderMap| async move {
            if h.get("cookie").is_some_and(|c| c == "member=admin") {
                (
                    StatusCode::ACCEPTED,
                    [
                        ("X-Auth-Request-Email", "admin@example.com"),
                        ("X-Auth-Request-User", "admin@example.com"),
                    ],
                )
            } else {
                (
                    StatusCode::UNAUTHORIZED,
                    [("X-Auth-Request-Email", ""), ("X-Auth-Request-User", "")],
                )
            }
        }),
    );
    let (auth_url, _auth) = serve(auth).await?;
    let cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\nauth_url={:?}\nfirewall_socket={:?}",
        dir.path().display().to_string(),
        format!("{auth_url}/oauth2/auth"),
        socket.display().to_string()
    ))?;
    platform::member(&cfg, "admin@example.com", "Admin", true, true)?;
    let c = Arc::new(Controller::open(
        cfg.clone(),
        Arc::new(Docker {
            settings: cfg.controller.clone(),
        }),
    )?);
    let (url, _server) = serve(portal::router(portal::Platform::open(c)?)).await?;
    let http = reqwest::Client::new();
    let request = || {
        http.get(format!("{url}/api/me"))
            .header("host", HOST)
            .header("x-infuser-client-ip", "192.0.2.10")
    };
    assert_eq!(request().send().await?.status(), 401);
    let me: Value = request()
        .header("cookie", "member=admin")
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(me["game_ports_admitted"], true);
    assert_eq!(received.await?, "192.0.2.10\n");
    drop(helper);
    // The rate-limit cache avoids a subprocess/helper operation on every asset/request.
    let me: Value = request()
        .header("cookie", "member=admin")
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(me["game_ports_admitted"], true);
    Ok(())
}

#[tokio::test]
async fn web_upload_accepts_exact_limits_and_rejects_one_over() -> Result<()> {
    use axum::body::{Body, Bytes, to_bytes};
    use axum::http::Request;
    use tower::ServiceExt;

    let temp = tempfile::tempdir()?;
    let cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\ndisk_reserve_mb=64\ncontent_budget_mb=1024",
        temp.path().display().to_string()
    ))?;
    let p = portal::Platform::open(Arc::new(Controller::open(
        cfg.clone(),
        Arc::new(Docker {
            settings: cfg.controller.clone(),
        }),
    )?))?;
    let (_, token) =
        p.db.edit(|d| platform::credential(d, "boundary", "publish", "test"))?;
    let router = portal::router(p.clone());
    let request = |method, path: &str, body| {
        router.clone().oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("host", HOST)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(body)
                .unwrap(),
        )
    };
    let caps = request("GET", "/api/publisher/capabilities", Body::empty()).await?;
    let caps: Value = serde_json::from_slice(&to_bytes(caps.into_body(), 65536).await?)?;
    let mib = 1024 * 1024;
    assert_eq!(caps["max_file_bytes"], 128 * mib);
    assert_eq!(caps["max_build_bytes"], 512 * mib);
    let build = "/api/publisher/apps/boundary/builds/one";
    let body = json!({"manifest":{"schema_version":1,"app_id":"boundary","title":"Boundary","play_modes":["solo"],"solo_runtime":"client_only"}});
    assert_eq!(
        request("PUT", build, Body::from(body.to_string()))
            .await?
            .status(),
        200
    );

    let chunk = Bytes::from(vec![0; mib as usize]);
    let payload = |extra| {
        let chunks = std::iter::repeat_n(chunk.clone(), 128).chain(extra);
        Body::from_stream(futures_util::stream::iter(
            chunks.map(Ok::<_, std::io::Error>),
        ))
    };
    let put = |name, body| request("PUT", &format!("{build}/files/{name}"), body);
    assert_eq!(
        put("last.bin", payload(Some(Bytes::from_static(b"x"))))
            .await?
            .status(),
        413
    );
    // Seed only the inventory. The last real upload reaches all three limits together.
    p.db.edit(|d| {
        let files = Arc::make_mut(&mut d.builds.get_mut("boundary/one").unwrap().files);
        for i in 0..8191 {
            files.insert(format!("{i}.bin"), if i < 3 { 128 * mib } else { 0 });
        }
        Ok(())
    })?;
    assert_eq!(put("last.bin", payload(None)).await?.status(), 200);
    assert_eq!(put("new.bin", Body::empty()).await?.status(), 413);
    assert_eq!(put("3.bin", Body::from("x")).await?.status(), 413);
    // Replacing an existing file at the count limit must still work.
    assert_eq!(put("last.bin", Body::from("x")).await?.status(), 200);
    assert_eq!(p.db.catalog()?.builds["boundary/one"].files.len(), 8192);
    Ok(())
}

fn write_storage_rollback_pins(root: &std::path::Path, keys: &[&str]) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let pins = json!({
        "version": 1,
        "snapshot_release": "bootstrap",
        "snapshot_sha256": "0".repeat(64),
        "captured_at": infuser::controller::now(),
        "daemon_release": infuser::BUILD_SHA,
        "build_keys": keys,
    });
    let path = root.join("storage-rollback-pins.json");
    std::fs::write(&path, serde_json::to_vec(&pins)?)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[tokio::test]
async fn storage_cleanup_preserves_current_previous_and_saves() -> Result<()> {
    use axum::body::Body;
    use axum::http::Request;
    use sha2::{Digest, Sha256};
    use std::io::{Cursor, Write};
    use tower::ServiceExt;

    const DAY: u64 = 86400;
    let temp = tempfile::tempdir()?;
    let cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\ndisk_reserve_mb=64\ncontent_budget_mb=1024",
        temp.path().display().to_string()
    ))?;
    let p = portal::Platform::open(Arc::new(Controller::open(
        cfg.clone(),
        Arc::new(Docker {
            settings: cfg.controller.clone(),
        }),
    )?))?;
    let (_, token) =
        p.db.edit(|d| platform::credential(d, "lifecycle", "publish", "test"))?;
    let router = portal::router(p.clone());
    let request = |method, path: &str, body| {
        router.clone().oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("host", HOST)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(body)
                .unwrap(),
        )
    };

    let manifest = json!({"manifest":{"schema_version":1,"app_id":"lifecycle","title":"Lifecycle","play_modes":["solo"],"solo_runtime":"client_only"}});
    let script = "<script type=module src='/_infuser/sdk.js'></script>";
    let hash = |bytes: &[u8]| {
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("game.exe", zip::write::SimpleFileOptions::default())?;
    zip.write_all(b"MZfixture")?;
    let archive = zip.finish()?.into_inner();
    let native = json!({"version":1,"engine":"godot","native_only":false,"platforms":{"windows-x86_64":{"archive":"infuser-native/windows-x86_64.zip","sha256":hash(&archive),"bytes":archive.len(),"entrypoint":"game.exe","files":{"game.exe":{"sha256":hash(b"MZfixture"),"bytes":9}}}}});

    // All build records and their web/native files go through the publisher API.
    for build in ["one", "two", "three", "draft"] {
        let base = format!("/api/publisher/apps/lifecycle/builds/{build}");
        assert_eq!(
            request("PUT", &base, Body::from(manifest.to_string()))
                .await?
                .status(),
            200
        );
        for (path, body) in [
            ("index.html", script.as_bytes().to_vec()),
            ("infuser-native/v1.json", serde_json::to_vec(&native)?),
            ("infuser-native/windows-x86_64.zip", archive.clone()),
        ] {
            assert_eq!(
                request("PUT", &format!("{base}/files/{path}"), Body::from(body))
                    .await?
                    .status(),
                200
            );
        }
        if build != "draft" {
            assert_eq!(
                request(
                    "POST",
                    &format!("{base}/publish"),
                    Body::from(r#"{"listed":false}"#)
                )
                .await?
                .status(),
                200
            );
        }
    }
    let content = temp.path().join("content/lifecycle");
    let mode = temp.path().join("storage-cleanup.mode");
    let saved = json!({"stars":7});
    assert_eq!(
        p.db.save_write("owner", "lifecycle", "progress", 0, &saved)?,
        1
    );
    let first = infuser::controller::now() + 1;

    // No opt-in: even very old artifacts must be left alone.
    p.cleanup_storage_at(first + 8 * DAY)?;
    assert!(content.join("one/index.html").is_file());
    assert!(content.join("draft/index.html").is_file());

    std::fs::write(&mode, "delete\n")?;
    // Missing rollback pins must fail closed, including for expired drafts.
    let _ = p.cleanup_storage_at(first + 8 * DAY);
    assert!(content.join("one/index.html").is_file());
    assert!(content.join("draft/index.html").is_file());

    write_storage_rollback_pins(temp.path(), &[])?;
    p.cleanup_storage_at(first)?;
    assert!(content.join("one/index.html").is_file());
    assert!(content.join("draft/index.html").is_file());

    // Once the superseded build is eligible, report mode must not remove it.
    std::fs::write(&mode, "report\n")?;
    p.cleanup_storage_at(first + DAY + 1)?;
    assert!(content.join("one/index.html").is_file());
    assert!(p.db.catalog()?.builds.contains_key("lifecycle/one"));

    std::fs::write(&mode, "delete\n")?;
    // Retire the catalog row, but preserve files for a retained rollback
    // snapshot. A later snapshot of the new catalog can release the pin.
    write_storage_rollback_pins(temp.path(), &["lifecycle/one"])?;
    p.cleanup_storage_at(first + DAY + 1)?;
    assert!(content.join("one/index.html").is_file());
    assert!(!p.db.catalog()?.builds.contains_key("lifecycle/one"));
    {
        let conn = p.db.connection.lock().unwrap();
        let pending: u64 = conn.query_row(
            "SELECT count(*) FROM storage_pending_delete WHERE build_key=?1",
            ["lifecycle/one"],
            |r| r.get(0),
        )?;
        assert_eq!(pending, 1);
    }

    write_storage_rollback_pins(temp.path(), &[])?;
    // No opt-in or report mode must suppress automatic physical deletion,
    // even though the retirement transaction committed earlier.
    std::fs::remove_file(&mode)?;
    p.cleanup_storage_at(first + DAY + 1)?;
    assert!(content.join("one/index.html").is_file());
    std::fs::write(&mode, "report\n")?;
    p.cleanup_storage_at(first + DAY + 1)?;
    assert!(content.join("one/index.html").is_file());

    std::fs::write(&mode, "delete\n")?;
    let probation = temp.path().join("update-probation.json");
    std::fs::write(
        &probation,
        serde_json::to_vec(&json!({"version":1,"release":infuser::BUILD_SHA}))?,
    )?;
    let _ = p.cleanup_storage_at(first + DAY + 1);
    assert!(content.join("one/index.html").is_file());
    std::fs::remove_file(probation)?;
    p.cleanup_storage_at(first + DAY + 1)?;
    assert!(!content.join("one").exists());
    assert!(!p.db.catalog()?.builds.contains_key("lifecycle/one"));
    assert!(content.join("draft/index.html").is_file());

    // The draft gets a full week after its most recent actual upload.
    p.cleanup_storage_at(first + 7 * DAY + 1)?;
    assert!(!content.join("draft").exists());
    let data = p.db.catalog()?;
    assert!(!data.builds.contains_key("lifecycle/draft"));
    assert_eq!(data.apps["lifecycle"].build, "three");
    for build in ["two", "three"] {
        assert!(data.builds.contains_key(&format!("lifecycle/{build}")));
        assert!(content.join(build).join("index.html").is_file());
        assert_eq!(
            std::fs::read(
                content
                    .join(build)
                    .join("infuser-native/windows-x86_64.zip")
            )?,
            archive
        );
    }
    assert_eq!(
        p.db.save_read("owner", "lifecycle", "progress")?,
        (1, saved)
    );
    Ok(())
}

#[tokio::test]
async fn storage_cleanup_retries_retirement_and_skips_an_active_upload() -> Result<()> {
    use axum::body::{Body, Bytes};
    use axum::http::Request;
    use tower::ServiceExt;

    let temp = tempfile::tempdir()?;
    let cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\ndisk_reserve_mb=64\ncontent_budget_mb=1024",
        temp.path().display().to_string()
    ))?;
    let p = portal::Platform::open(Arc::new(Controller::open(
        cfg.clone(),
        Arc::new(Docker {
            settings: cfg.controller.clone(),
        }),
    )?))?;
    let (_, token) =
        p.db.edit(|d| platform::credential(d, "retirement", "publish", "test"))?;
    let router = portal::router(p.clone());
    let request = |method, path: &str, body| {
        router.clone().oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("host", HOST)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(body)
                .unwrap(),
        )
    };
    let base = "/api/publisher/apps/retirement/builds/live";
    let file = format!("{base}/files/index.html");
    let manifest = json!({"manifest":{"schema_version":1,"app_id":"retirement","title":"Retirement","play_modes":["solo"],"solo_runtime":"client_only"}});
    assert_eq!(
        request("PUT", base, Body::from(manifest.to_string()))
            .await?
            .status(),
        200
    );
    assert_eq!(
        request("PUT", &file, Body::from("before")).await?.status(),
        200
    );

    // Simulate a restart after catalog retirement committed but before artifact
    // deletion, alongside a stale queue row for an ID that now exists again.
    let content = temp.path().join("content/retirement");
    let retired = content.join("retired");
    std::fs::create_dir_all(&retired)?;
    std::fs::write(retired.join("old.txt"), "retired")?;
    {
        let conn = p.db.connection.lock().unwrap();
        for key in ["retirement/retired", "retirement/live"] {
            conn.execute(
                "INSERT INTO storage_pending_delete(build_key) VALUES(?1)",
                [key],
            )?;
        }
    }

    // Mode is off, but a previously committed retirement still needs completion.
    p.cleanup_storage_at(infuser::controller::now())?;
    assert!(!retired.exists());
    assert!(p.db.catalog()?.builds.contains_key("retirement/live"));
    assert_eq!(
        std::fs::read_to_string(content.join("live/index.html"))?,
        "before"
    );
    {
        let conn = p.db.connection.lock().unwrap();
        let pending: u64 =
            conn.query_row("SELECT count(*) FROM storage_pending_delete", [], |r| {
                r.get(0)
            })?;
        assert_eq!(pending, 0);
    }

    // Hold a genuine publisher upload open while the periodic collector runs
    // with an otherwise expired draft. It must skip the active app, not wait
    // for or remove it.
    write_storage_rollback_pins(temp.path(), &[])?;
    std::fs::write(temp.path().join("storage-cleanup.mode"), "delete\n")?;
    let (entered, entered_rx) = tokio::sync::oneshot::channel();
    let (finish, finish_rx) = tokio::sync::oneshot::channel();
    let body = Body::from_stream(futures_util::stream::once(async move {
        entered.send(()).unwrap();
        finish_rx.await.unwrap();
        Ok::<_, std::io::Error>(Bytes::from_static(b"after"))
    }));
    let upload = tokio::spawn(request("PUT", &file, body));
    tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx).await??;
    let cleanup = p.clone();
    let task = tokio::task::spawn_blocking(move || {
        cleanup.cleanup_storage_at(infuser::controller::now() + 8 * 86400)
    });
    let collected = tokio::time::timeout(std::time::Duration::from_secs(10), task).await;
    finish.send(()).unwrap();
    collected???;
    assert_eq!(upload.await??.status(), 200);
    assert!(p.db.catalog()?.builds.contains_key("retirement/live"));
    assert_eq!(
        std::fs::read_to_string(content.join("live/index.html"))?,
        "after"
    );
    Ok(())
}

#[tokio::test]
async fn storage_lock_does_not_change_off_mode_manual_removal() -> Result<()> {
    use axum::body::Body;
    use axum::http::Request;
    use std::os::unix::fs::OpenOptionsExt;
    use tower::ServiceExt;

    let temp = tempfile::tempdir()?;
    let cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\ndisk_reserve_mb=64\ncontent_budget_mb=1024",
        temp.path().display().to_string()
    ))?;
    let p = portal::Platform::open(Arc::new(Controller::open(
        cfg.clone(),
        Arc::new(Docker {
            settings: cfg.controller.clone(),
        }),
    )?))?;
    let (_, token) =
        p.db.edit(|d| platform::credential(d, "locking", "publish", "test"))?;
    let router = portal::router(p.clone());
    let request = |method, path: &str, body| {
        router.clone().oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("host", HOST)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(body)
                .unwrap(),
        )
    };
    let manifest = json!({"manifest":{"schema_version":1,"app_id":"locking","title":"Locking","play_modes":["solo"],"solo_runtime":"client_only"}});
    for build in ["manual", "expired"] {
        let base = format!("/api/publisher/apps/locking/builds/{build}");
        assert_eq!(
            request("PUT", &base, Body::from(manifest.to_string()))
                .await?
                .status(),
            200
        );
        assert_eq!(
            request(
                "PUT",
                &format!("{base}/files/index.html"),
                Body::from("draft")
            )
            .await?
            .status(),
            200
        );
    }
    let state = temp.path();
    let content = state.join("content/locking");
    let lock_path = state.join("storage-rollback.lock");
    let later = infuser::controller::now() + 8 * 86400;
    p.cleanup_storage_at(later)?;
    assert!(
        !lock_path.exists(),
        "off mode must not create a snapshot lock"
    );
    let automatic = content.join("automatic");
    std::fs::create_dir_all(&automatic)?;
    std::fs::write(automatic.join("index.html"), "retired")?;
    p.db.connection.lock().unwrap().execute(
        "INSERT INTO storage_pending_delete(build_key,automatic) VALUES(?1,1)",
        ["locking/automatic"],
    )?;
    let lock = std::fs::OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&lock_path)?;
    lock.lock()?;

    // The opt-in collector's lock should not gate baseline publisher deletes.
    assert_eq!(
        request(
            "DELETE",
            "/api/publisher/apps/locking/builds/manual",
            Body::empty()
        )
        .await?
        .status(),
        200
    );
    assert!(!content.join("manual").exists());
    assert!(automatic.join("index.html").is_file());
    assert_eq!(p.cleanup_storage_at(later)?, 0);
    assert!(automatic.join("index.html").is_file());
    assert!(content.join("expired/index.html").is_file());

    // A collector in an enabled mode must defer to a competing snapshot.
    write_storage_rollback_pins(state, &[])?;
    let mode = state.join("storage-cleanup.mode");
    for value in ["report\n", "delete\n"] {
        std::fs::write(&mode, value)?;
        assert_eq!(p.cleanup_storage_at(later)?, 0);
        assert!(automatic.join("index.html").is_file());
        assert!(content.join("expired/index.html").is_file());
        assert!(p.db.catalog()?.builds.contains_key("locking/expired"));
    }
    // With deletion enabled, an explicit publisher removal also defers to
    // the snapshot lock, without retiring the catalog or touching content.
    assert_eq!(
        request(
            "DELETE",
            "/api/publisher/apps/locking/builds/expired",
            Body::empty()
        )
        .await?
        .status(),
        503
    );
    assert!(p.db.catalog()?.builds.contains_key("locking/expired"));
    assert!(content.join("expired/index.html").is_file());
    drop(lock);
    p.cleanup_storage_at(later)?;
    assert!(!automatic.exists());
    assert!(!content.join("expired").exists());
    assert!(!p.db.catalog()?.builds.contains_key("locking/expired"));
    Ok(())
}

#[tokio::test]
async fn storage_cleanup_respects_independent_build_references() -> Result<()> {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    let temp = tempfile::tempdir()?;
    let cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\ndisk_reserve_mb=64\ncontent_budget_mb=1024",
        temp.path().display().to_string()
    ))?;
    let p = portal::Platform::open(Arc::new(Controller::open(
        cfg.clone(),
        Arc::new(Docker {
            settings: cfg.controller.clone(),
        }),
    )?))?;
    let (_, token) =
        p.db.edit(|d| platform::credential(d, "references", "publish", "test"))?;
    let router = portal::router(p.clone());
    let request = |method, path: &str, body| {
        router.clone().oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("host", HOST)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(body)
                .unwrap(),
        )
    };
    let manifest = json!({"manifest":{"schema_version":1,"app_id":"references","title":"References","play_modes":["solo"],"solo_runtime":"client_only"}});
    let script = "<script type=module src='/_infuser/sdk.js'></script>";
    for build in [
        "live",
        "native",
        "queued",
        "shared",
        "disposable",
        "previous",
        "current",
        "packaging",
    ] {
        let base = format!("/api/publisher/apps/references/builds/{build}");
        assert_eq!(
            request("PUT", &base, Body::from(manifest.to_string()))
                .await?
                .status(),
            200
        );
        assert_eq!(
            request(
                "PUT",
                &format!("{base}/files/index.html"),
                Body::from(script)
            )
            .await?
            .status(),
            200
        );
        if build != "packaging" {
            assert_eq!(
                request(
                    "POST",
                    &format!("{base}/publish"),
                    Body::from(r#"{"listed":false}"#)
                )
                .await?
                .status(),
                200
            );
        }
    }
    let time = infuser::controller::now() + 8 * 86400;
    // Inject persisted reference records to control time without a real
    // browser, device, or Docker daemon. They refer to distinct historical
    // publications, none of which are current or the latest predecessor.
    p.db.edit(|d| {
        d.launches.insert(
            "live-session".into(),
            serde_json::from_value(json!({
                "app":"references","build":"live","email":"user@example.com",
                "guest":false,"host":"game.example.com","token_hash":"fixture",
                "exchanged":true,"expires":time+3*86400,"ended":false,
                "grant_expires":time+3*86400,"seen":time,"lease_id":null,"lease_token":null
            }))?,
        );
        d.pending_promotions.insert(
            "references".into(),
            platform::PendingPromotion {
                build: "queued".into(),
                listed: false,
                queued_at: infuser::controller::now(),
                allow_sdk_downgrade: false,
                failure: None,
            },
        );
        // A group-local deployment may still play an older publication
        // even while the source game's active publication advances.
        d.groups.names.insert("other".into(), "Other group".into());
        let shared = d.ensure_deployment("references", "other")?;
        d.deployments.get_mut(&shared).unwrap().active.build = "shared".into();
        let mut job = infuser::server_package::Job::new(serde_json::from_value(json!({
            "runtime":"node","node_major":22,"entry":"main.js"
        }))?);
        job.state = infuser::server_package::Phase::Queued;
        d.server_builds.insert("references/packaging".into(), job);
        Ok(())
    })?;
    p.db.native_edit(|_, native| {
        native.requests.insert(
            "handoff".into(),
            serde_json::from_value(json!({
                "email":"user@example.com","app":"references","build":"native",
                "platform":"windows-x86_64","guest":false,"expires":time+3*86400
            }))?,
        );
        Ok(())
    })?;
    let content = temp.path().join("content/references");
    write_storage_rollback_pins(temp.path(), &[])?;
    std::fs::write(temp.path().join("storage-cleanup.mode"), "delete\n")?;
    p.cleanup_storage_at(time)?;
    p.cleanup_storage_at(time + 86401)?;
    let data = p.db.catalog()?;
    assert!(!data.builds.contains_key("references/disposable"));
    assert!(!content.join("disposable").exists());
    assert!(data.deployments.values().any(|deployment| {
        deployment.app == "references" && deployment.active.build == "shared"
    }));
    for build in [
        "live",
        "native",
        "queued",
        "shared",
        "packaging",
        "previous",
        "current",
    ] {
        assert!(data.builds.contains_key(&format!("references/{build}")));
        assert!(content.join(build).join("index.html").is_file());
    }
    Ok(())
}

#[tokio::test]
async fn publisher_build_limit_reclaims_expired_drafts_with_throttling() -> Result<()> {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    let temp = tempfile::tempdir()?;
    let cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\ndisk_reserve_mb=64\ncontent_budget_mb=1024",
        temp.path().display().to_string()
    ))?;
    let p = portal::Platform::open(Arc::new(Controller::open(
        cfg.clone(),
        Arc::new(Docker {
            settings: cfg.controller.clone(),
        }),
    )?))?;
    let (_, token) =
        p.db.edit(|d| platform::credential(d, "pressure", "publish", "test"))?;
    let router = portal::router(p.clone());
    let manifest = json!({"manifest":{"schema_version":1,"app_id":"pressure","title":"Pressure","play_modes":["solo"],"solo_runtime":"client_only"}});
    let create = |build: &str| {
        router.clone().oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/publisher/apps/pressure/builds/{build}"))
                .header("host", HOST)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(manifest.to_string()))
                .unwrap(),
        )
    };
    for n in 0..12 {
        assert_eq!(create(&format!("draft-{n}")).await?.status(), 200);
    }
    assert_eq!(p.db.catalog()?.builds.len(), 12);

    // Move only the fixture's persisted lifecycle clock back by eight days;
    // this makes a real draft eligible without large files or sleeps.
    let stale = |key: &str| -> Result<()> {
        let time = infuser::controller::now() - 8 * 86400;
        assert_eq!(
            p.db.connection.lock().unwrap().execute(
                "UPDATE build_storage_lifecycle SET first_seen=?2,last_activity=?2 WHERE build_key=?1",
                rusqlite::params![key, time],
            )?,
            1
        );
        Ok(())
    };
    stale("pressure/draft-0")?;
    write_storage_rollback_pins(temp.path(), &[])?;
    std::fs::write(temp.path().join("storage-cleanup.mode"), "delete\n")?;

    // Creating the thirteenth build runs reclaim before acquiring the game's
    // mutation lock. Reclaim frees the expired slot; creation still uses the
    // normal 12-build admission path.
    assert_eq!(create("new").await?.status(), 200);
    let data = p.db.catalog()?;
    assert_eq!(data.builds.len(), 12);
    assert!(!data.builds.contains_key("pressure/draft-0"));
    assert!(data.builds.contains_key("pressure/new"));

    // Cap admission is not the throttled installation-wide scan. A second
    // create still drops this app's oldest remaining draft. An expired draft
    // on another app stays, because that scan does not run again yet.
    let (_, other_token) =
        p.db.edit(|d| platform::credential(d, "other", "publish", "test"))?;
    let other = router.clone().oneshot(
        Request::builder()
            .method("PUT")
            .uri("/api/publisher/apps/other/builds/old")
            .header("host", HOST)
            .header("authorization", format!("Bearer {other_token}"))
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"manifest":{"schema_version":1,"app_id":"other","title":"Other","play_modes":["solo"],"solo_runtime":"client_only"}}).to_string(),
            ))
            .unwrap(),
    );
    assert_eq!(other.await?.status(), 200);
    stale("other/old")?;
    assert_eq!(create("next").await?.status(), 200);
    let data = p.db.catalog()?;
    assert_eq!(
        data.builds
            .keys()
            .filter(|key| key.starts_with("pressure/"))
            .count(),
        12
    );
    assert!(!data.builds.contains_key("pressure/draft-1"));
    assert!(data.builds.contains_key("pressure/next"));
    assert!(data.builds.contains_key("other/old"));
    Ok(())
}

#[tokio::test]
async fn publisher_build_cap_retires_oldest_fresh_draft_not_live_or_predecessor() -> Result<()> {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    let temp = tempfile::tempdir()?;
    let cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\ndisk_reserve_mb=64\ncontent_budget_mb=1024",
        temp.path().display().to_string()
    ))?;
    let p = portal::Platform::open(Arc::new(Controller::open(
        cfg.clone(),
        Arc::new(Docker {
            settings: cfg.controller.clone(),
        }),
    )?))?;
    let (_, token) =
        p.db.edit(|d| platform::credential(d, "full", "publish", "test"))?;
    let router = portal::router(p.clone());
    let manifest = json!({"manifest":{"schema_version":1,"app_id":"full","title":"Full","play_modes":["solo"],"solo_runtime":"client_only"}});
    let create = |build: &str| {
        router.clone().oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/publisher/apps/full/builds/{build}"))
                .header("host", HOST)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(manifest.to_string()))
                .unwrap(),
        )
    };
    let upload = |build: &str| {
        router.clone().oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!(
                    "/api/publisher/apps/full/builds/{build}/files/index.html"
                ))
                .header("host", HOST)
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from("play"))
                .unwrap(),
        )
    };
    let publish = |build: &str| {
        router.clone().oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/publisher/apps/full/builds/{build}/publish"))
                .header("host", HOST)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(r#"{"listed":false}"#))
                .unwrap(),
        )
    };
    // The predecessor is older than every draft. A plain oldest-row delete
    // would take it. These drafts are fresh: nothing has reached the 7-day age.
    for build in ["previous", "live"] {
        assert_eq!(create(build).await?.status(), 200);
        assert_eq!(upload(build).await?.status(), 200);
        assert_eq!(publish(build).await?.status(), 200);
    }
    for n in 0..10 {
        assert_eq!(create(&format!("draft-{n:02}")).await?.status(), 200);
    }
    assert_eq!(upload("draft-00").await?.status(), 200);
    assert_eq!(p.db.catalog()?.builds.len(), 12);
    // Report mode must still free the slot. Valid pins let unpinned bytes go.
    std::fs::write(temp.path().join("storage-cleanup.mode"), "report\n")?;
    write_storage_rollback_pins(temp.path(), &[])?;

    assert_eq!(create("extra").await?.status(), 200);
    let data = p.db.catalog()?;
    assert_eq!(data.builds.len(), 12);
    assert_eq!(data.apps["full"].build, "live");
    assert!(data.builds.contains_key("full/live"));
    assert!(data.builds.contains_key("full/previous"));
    assert!(data.builds.contains_key("full/extra"));
    assert!(data.builds.contains_key("full/draft-01"));
    assert!(!data.builds.contains_key("full/draft-00"));
    let content = temp.path().join("content/full");
    assert!(!content.join("draft-00").exists());
    assert!(content.join("live/index.html").is_file());
    assert!(content.join("previous/index.html").is_file());
    Ok(())
}

#[tokio::test]
async fn publisher_build_cap_keeps_protected_builds() -> Result<()> {
    use axum::body::{Body, to_bytes};
    use axum::http::Request;
    use tower::ServiceExt;

    let temp = tempfile::tempdir()?;
    let cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\ndisk_reserve_mb=64\ncontent_budget_mb=1024",
        temp.path().display().to_string()
    ))?;
    let p = portal::Platform::open(Arc::new(Controller::open(
        cfg.clone(),
        Arc::new(Docker {
            settings: cfg.controller.clone(),
        }),
    )?))?;
    let (_, token) =
        p.db.edit(|d| platform::credential(d, "held", "publish", "test"))?;
    let router = portal::router(p.clone());
    let manifest = json!({"manifest":{"schema_version":1,"app_id":"held","title":"Held","play_modes":["solo"],"solo_runtime":"client_only"}});
    let send = |method: &'static str, path: String, body: String| {
        router.clone().oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("host", HOST)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
    };
    for n in 0..12 {
        let build = format!("b{n:02}");
        assert_eq!(
            send(
                "PUT",
                format!("/api/publisher/apps/held/builds/{build}"),
                manifest.to_string()
            )
            .await?
            .status(),
            200
        );
    }
    for build in ["b10", "b11"] {
        assert_eq!(
            send(
                "PUT",
                format!("/api/publisher/apps/held/builds/{build}/files/index.html"),
                "play".into(),
            )
            .await?
            .status(),
            200
        );
        assert_eq!(
            send(
                "POST",
                format!("/api/publisher/apps/held/builds/{build}/publish"),
                r#"{"listed":false}"#.into(),
            )
            .await?
            .status(),
            200
        );
    }
    let time = infuser::controller::now();
    p.db.edit(|d| {
        for n in 0..7 {
            d.launches.insert(
                format!("launch-{n}"),
                serde_json::from_value(json!({
                    "app":"held","build":format!("b{n:02}"),"email":"user@example.com",
                    "guest":false,"host":"game.example.com","token_hash":"fixture",
                    "exchanged":true,"expires":time+3*86400,"ended":false,
                    "grant_expires":time+3*86400,"seen":time,"lease_id":null,"lease_token":null
                }))?,
            );
        }
        d.betas.insert(
            "held".into(),
            platform::Beta {
                build: "b07".into(),
                owner: "publisher@example.com".into(),
                updated: time,
            },
        );
        d.pending_promotions.insert(
            "held".into(),
            platform::PendingPromotion {
                build: "b08".into(),
                listed: false,
                queued_at: time,
                allow_sdk_downgrade: false,
                failure: None,
            },
        );
        let mut job = infuser::server_package::Job::new(serde_json::from_value(json!({
            "runtime":"node","node_major":22,"entry":"main.js"
        }))?);
        job.state = infuser::server_package::Phase::Queued;
        d.server_builds.insert("held/b09".into(), job);
        Ok(())
    })?;
    std::fs::write(temp.path().join("storage-cleanup.mode"), "report\n")?;
    write_storage_rollback_pins(temp.path(), &[])?;

    let response = send(
        "PUT",
        "/api/publisher/apps/held/builds/b12".into(),
        manifest.to_string(),
    )
    .await?;
    assert_eq!(response.status(), 413);
    let body: Value = serde_json::from_slice(&to_bytes(response.into_body(), 65536).await?)?;
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("DELETE /api/publisher/apps/APP/builds/BUILD")
    );
    let data = p.db.catalog()?;
    assert_eq!(data.apps["held"].build, "b11");
    for n in 0..12 {
        assert!(data.builds.contains_key(&format!("held/b{n:02}")));
    }
    assert!(!data.builds.contains_key("held/b12"));
    Ok(())
}

#[tokio::test]
async fn publisher_build_cap_does_not_retire_when_create_fails() -> Result<()> {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    let temp = tempfile::tempdir()?;
    let cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\ndisk_reserve_mb=64\ncontent_budget_mb=1024",
        temp.path().display().to_string()
    ))?;
    let p = portal::Platform::open(Arc::new(Controller::open(
        cfg.clone(),
        Arc::new(Docker {
            settings: cfg.controller.clone(),
        }),
    )?))?;
    let (_, token) =
        p.db.edit(|d| platform::credential(d, "churn", "publish", "test"))?;
    let router = portal::router(p.clone());
    let manifest = json!({"manifest":{"schema_version":1,"app_id":"churn","title":"Churn","play_modes":["solo"],"solo_runtime":"client_only"}});
    let put = |build: &str, body: String| {
        router.clone().oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/publisher/apps/churn/builds/{build}"))
                .header("host", HOST)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
    };
    for n in 0..12 {
        assert_eq!(
            put(&format!("draft-{n:02}"), manifest.to_string())
                .await?
                .status(),
            200
        );
    }
    // Report mode would retire the oldest draft for a valid create. A rejected
    // request must leave that draft in place.
    std::fs::write(temp.path().join("storage-cleanup.mode"), "report\n")?;
    write_storage_rollback_pins(temp.path(), &[])?;

    assert_eq!(put("draft-00", manifest.to_string()).await?.status(), 409);
    let invalid = json!({"manifest":{"schema_version":2,"app_id":"churn","title":"Churn","play_modes":["solo"],"solo_runtime":"client_only"}});
    assert_eq!(put("extra", invalid.to_string()).await?.status(), 400);
    let data = p.db.catalog()?;
    assert_eq!(data.builds.len(), 12);
    for n in 0..12 {
        assert!(data.builds.contains_key(&format!("churn/draft-{n:02}")));
    }
    assert!(!data.builds.contains_key("churn/extra"));
    Ok(())
}
