//! Cross-group gifts: opt-in per group, visit wins, and each copy starts fresh.
use anyhow::{Result, ensure};
use axum::{Router, http::HeaderMap, routing::get};
use infuser::{
    config::{Config, Game},
    controller::{Controller, now},
    docker::Docker,
    platform::{self, gifts::Gift},
    portal,
    store::Phase,
};
use reqwest::{Client, Method, RequestBuilder};
use serde_json::{Value, json};
use std::sync::Arc;

struct Running(tokio::task::JoinHandle<()>);
impl Drop for Running {
    fn drop(&mut self) {
        self.0.abort();
    }
}
async fn serve(router: Router) -> Result<(String, Running)> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    Ok((
        url,
        Running(tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        })),
    ))
}
async fn ok(request: RequestBuilder) -> Result<Value> {
    let response = request.send().await?;
    let status = response.status();
    let value: Value = response.json().await?;
    ensure!(status.is_success(), "{status}: {value}");
    Ok(value)
}
async fn status_of(request: RequestBuilder) -> Result<(u16, Value)> {
    let response = request.send().await?;
    let status = response.status().as_u16();
    let value: Value = response.json().await.unwrap_or(json!({}));
    Ok((status, value))
}
struct Web {
    url: String,
    http: Client,
}
impl Web {
    fn member(&self, who: &str, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.url))
            .header("host", "games.example.com")
            .header("origin", "https://games.example.com")
            .header("cookie", format!("{who}@example.com"))
    }
    fn key(&self, key: &str, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.url))
            .header("host", "games.example.com")
            .bearer_auth(key)
    }
    async fn publish(&self, who: &str, title: &str) -> Result<(String, String)> {
        let setup = ok(self
            .member(who, Method::POST, "/api/my-games")
            .json(&json!({"title": title})))
        .await?;
        let app = setup["app_id"].as_str().unwrap().to_owned();
        let token = setup["setup_code"]
            .as_str()
            .unwrap()
            .strip_prefix("infuser_setup_")
            .unwrap();
        let claim = ok(self
            .key("", Method::POST, "/api/publisher/claim")
            .json(&json!({"token": token, "app_id": app})))
        .await?;
        let key = claim["token"].as_str().unwrap().to_owned();
        self.publish_build(&key, &app, "first", title).await?;
        Ok((app, key))
    }
    async fn publish_build(&self, key: &str, app: &str, build: &str, title: &str) -> Result<()> {
        let path = format!("/api/publisher/apps/{app}/builds/{build}");
        ok(self.key(key, Method::PUT, &path).json(&json!({"manifest":{"schema_version":1,"app_id":app,"title":title,"play_modes":["solo"],"solo_runtime":"client_only"},"server":null}))).await?;
        ok(self
            .key(key, Method::PUT, &format!("{path}/files/index.html"))
            .body("<script type=module src='/_infuser/sdk.js'></script>"))
        .await?;
        ok(self
            .key(key, Method::POST, &format!("{path}/publish"))
            .json(&json!({"listed": true})))
        .await?;
        Ok(())
    }
    async fn launch(&self, who: &str, app: &str) -> Result<GameSession> {
        let launch = ok(self
            .member(who, Method::POST, &format!("/api/apps/{app}/launch"))
            .json(&json!({})))
        .await?;
        let url = reqwest::Url::parse(launch["url"].as_str().unwrap())?;
        let token = url
            .fragment()
            .unwrap()
            .strip_prefix("infuser=")
            .unwrap()
            .to_owned();
        let game = GameSession {
            url: self.url.clone(),
            host: url.host_str().unwrap().into(),
            token,
            http: self.http.clone(),
        };
        ok(game
            .call(Method::POST, "/_infuser/session")
            .json(&json!({"token": game.token})))
        .await?;
        Ok(game)
    }
    async fn library(&self, who: &str) -> Result<Value> {
        ok(self.member(who, Method::GET, "/api/library")).await
    }
}
struct GameSession {
    url: String,
    host: String,
    token: String,
    http: Client,
}
impl GameSession {
    fn call(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.url))
            .header("host", &self.host)
            .header("origin", format!("https://{}", self.host))
            .bearer_auth(&self.token)
    }
}
fn card<'a>(library: &'a Value, app: &str) -> Option<&'a Value> {
    library["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == app)
}
fn author<'a>(library: &'a Value, app: &str) -> &'a str {
    card(library, app).unwrap()["authors"][0]["name"]
        .as_str()
        .unwrap()
}
fn pending_ids(library: &Value) -> Vec<String> {
    library["pending_gifts"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| row["id"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}
async fn boot(
    gifts: bool,
) -> Result<(
    tempfile::TempDir,
    portal::Platform,
    String,
    Running,
    Running,
)> {
    let tmp = tempfile::tempdir()?;
    let (auth_url, auth) = serve(Router::new().route(
        "/auth",
        get(|headers: HeaderMap| async move {
            (
                axum::http::StatusCode::ACCEPTED,
                [
                    (
                        "X-Auth-Request-Email",
                        headers.get("cookie").unwrap().to_str().unwrap().to_owned(),
                    ),
                    (
                        "X-Auth-Request-User",
                        headers.get("cookie").unwrap().to_str().unwrap().to_owned(),
                    ),
                ],
            )
        }),
    ))
    .await?;
    let cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\nauth_url={:?}\ndisk_reserve_mb=64\nprivate_groups=true\nvisits=true\ngifts={gifts}",
        tmp.path(),
        format!("{auth_url}/auth")
    ))?;
    platform::member(&cfg, "operator@example.com", "Operator", true, true)?;
    let platform = portal::Platform::open(Arc::new(Controller::open(
        cfg.clone(),
        Arc::new(Docker {
            settings: cfg.controller.clone(),
        }),
    )?))?;
    platform.db.edit(|data| {
        data.groups.operators.insert("operator@example.com".into());
        data.groups.names.insert("away".into(), "Away".into());
        data.invite_to_group("away", "visitor@example.com", "Visitor", true, true)?;
        data.invite_to_group("away", "stays@example.com", "Stays", false, true)?;
        Ok(())
    })?;
    let (url, server) = serve(portal::router(platform.clone())).await?;
    Ok((tmp, platform, url, server, auth))
}
fn legacy_server() -> Game {
    serde_json::from_value(json!({
        "image": format!("sha256:{}", "ab".repeat(32)),
        "container_port": 8080
    }))
    .unwrap()
}

#[tokio::test]
async fn gifts_wait_for_each_group_and_a_visit_wins() -> Result<()> {
    let (_tmp, platform, url, _server, _auth) = boot(true).await?;
    let web = Web {
        url,
        http: Client::new(),
    };
    let (forbidden, _) = status_of(
        web.member("visitor", Method::POST, "/api/operator/gifts")
            .json(&json!({"app": "game-quest"})),
    )
    .await?;
    assert_eq!(forbidden, 403, "only an operator can gift");

    let (quest, quest_key) = web.publish("operator", "Quest").await?;
    let (side, _) = web.publish("operator", "Side").await?;
    platform.db.edit(|data| {
        data.builds
            .get_mut(&format!("{side}/first"))
            .unwrap()
            .server = Some(legacy_server());
        Ok(())
    })?;
    let (blocked, body) = status_of(
        web.member("operator", Method::POST, "/api/operator/gifts")
            .json(&json!({"app": side})),
    )
    .await?;
    assert_eq!(blocked, 422, "{body}");
    assert!(
        body["error"]
            .as_str()
            .unwrap_or("")
            .contains("managed WebSocket")
    );
    platform.db.edit(|data| {
        data.builds
            .get_mut(&format!("{side}/first"))
            .unwrap()
            .server = None;
        Ok(())
    })?;
    let side_gift = ok(web
        .member("operator", Method::POST, "/api/operator/gifts")
        .json(&json!({"app": side})))
    .await?["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let quest_gift = ok(web
        .member("operator", Method::POST, "/api/operator/gifts")
        .json(&json!({"app": quest})))
    .await?["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let inventory = ok(web.member("operator", Method::GET, "/api/operator/gifts")).await?;
    assert!(
        inventory["gifts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|gift| gift["id"] == quest_gift
                && gift["pending"].as_array().unwrap().contains(&json!("away")))
    );
    let home = web.library("operator").await?;
    let away = web.library("visitor").await?;
    let member = web.library("stays").await?;
    assert!(card(&home, &quest).is_some());
    assert_eq!(author(&home, &quest), "Operator");
    assert!(
        card(&away, &quest).is_none(),
        "nothing is received automatically"
    );
    assert!(card(&member, &quest).is_none());
    assert!(pending_ids(&away).contains(&quest_gift));
    assert!(member.get("pending_gifts").is_none());
    assert!(home.get("pending_gifts").is_none() || !pending_ids(&home).contains(&quest_gift));

    platform.db.edit(|data| {
        data.builds
            .get_mut(&format!("{quest}/first"))
            .unwrap()
            .server = Some(legacy_server());
        Ok(())
    })?;
    let offered = ok(web.member("visitor", Method::GET, "/api/admin/gifts")).await?;
    let pending = offered["gifts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|gift| gift["id"] == quest_gift)
        .unwrap();
    assert!(pending["unavailable"].as_str().is_some());
    let (unaccepted, _) = status_of(web.member(
        "visitor",
        Method::POST,
        &format!("/api/admin/gifts/{quest_gift}/accept"),
    ))
    .await?;
    assert_eq!(unaccepted, 422);
    platform.db.edit(|data| {
        data.builds
            .get_mut(&format!("{quest}/first"))
            .unwrap()
            .server = None;
        Ok(())
    })?;

    let (not_admin, _) = status_of(web.member(
        "stays",
        Method::POST,
        &format!("/api/admin/gifts/{side_gift}/accept"),
    ))
    .await?;
    assert_eq!(not_admin, 403);
    ok(web.member(
        "visitor",
        Method::POST,
        &format!("/api/admin/gifts/{side_gift}/dismiss"),
    ))
    .await?;
    let after_dismiss = web.library("visitor").await?;
    assert!(!pending_ids(&after_dismiss).contains(&side_gift));
    assert!(card(&after_dismiss, &side).is_none());
    assert!(card(&web.library("operator").await?, &side).is_some());

    ok(web
        .member("operator", Method::POST, "/api/operator/groups")
        .json(&json!({"name":"Later","admin_email":"later@example.com","admin_name":"Later"})))
    .await?;
    let later = web.library("later").await?;
    assert!(
        pending_ids(&later).contains(&quest_gift) && pending_ids(&later).contains(&side_gift),
        "a group created after the gift still sees it as pending"
    );

    ok(web.member(
        "visitor",
        Method::POST,
        &format!("/api/admin/gifts/{quest_gift}/accept"),
    ))
    .await?;
    let accepted = web.library("visitor").await?;
    let away_card = card(&accepted, &quest).unwrap();
    assert_eq!(author(&accepted, &quest), "Infuser Community");
    assert_eq!(away_card["authors"][0]["id"], "infuser-community");
    assert_eq!(away_card["authors"][0]["avatar"], "pocket-arcade");
    assert_eq!(away_card["author"]["name"], "Infuser Community");
    assert!(away_card["reactions"].as_array().unwrap().is_empty());
    assert_ne!(away_card["deployment_id"], quest);
    assert_eq!(away_card["can_manage_visibility"], false);
    let away_deployment = away_card["deployment_id"].as_str().unwrap().to_owned();

    ok(web
        .member(
            "operator",
            Method::PUT,
            &format!("/api/apps/{quest}/reaction"),
        )
        .json(&json!({"emoji":"⭐","text":"from home"})))
    .await?;
    let still_fresh = web.library("visitor").await?;
    assert!(
        card(&still_fresh, &quest).unwrap()["reactions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    ok(web
        .member(
            "visitor",
            Method::PUT,
            &format!("/api/apps/{quest}/reaction"),
        )
        .json(&json!({"emoji":"👍","text":"from away"})))
    .await?;
    let home_library = web.library("operator").await?;
    let home_reactions = card(&home_library, &quest).unwrap()["reactions"]
        .as_array()
        .unwrap();
    assert!(home_reactions.iter().all(|row| row["text"] != "from away"));
    assert!(
        card(&web.library("visitor").await?, &quest).unwrap()["reactions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["text"] != "from home")
    );

    web.publish_build(&quest_key, &quest, "second", "Quest")
        .await?;
    let played = web.launch("visitor", &quest).await?;
    let empty = ok(played.call(Method::GET, "/_infuser/saves/quest")).await?;
    assert!(
        empty["data"].is_null(),
        "a gifted copy starts with empty saves"
    );
    let home_play = web.launch("operator", &quest).await?;
    ok(home_play
        .call(Method::PUT, "/_infuser/saves/quest")
        .json(&json!({"version": 0, "data": {"level": 1}})))
    .await?;
    let still_empty = ok(played.call(Method::GET, "/_infuser/saves/quest")).await?;
    assert!(still_empty["data"].is_null());
    assert_eq!(
        card(&web.library("visitor").await?, &quest).unwrap()["build"],
        "second"
    );

    let visits = ok(web.member("operator", Method::GET, "/api/operator/visits")).await?;
    let operator_id = visits["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|member| member["name"] == "Operator")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let visit = ok(web
        .member("operator", Method::POST, "/api/operator/visits")
        .json(&json!({"name":"Saturday","host_group":"away","participants":[operator_id],"games":[quest],"expires_at":now()+3600})))
    .await?["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let during = web.library("visitor").await?;
    assert_eq!(author(&during, &quest), "Operator");
    assert_ne!(
        card(&during, &quest).unwrap()["authors"][0]["id"],
        "infuser-community"
    );
    let visit_launch = web.launch("visitor", &quest).await?;
    let visit_context = ok(visit_launch.call(Method::GET, "/_infuser/context")).await?;
    assert!(visit_context["visit"].is_object());
    let later_before = web.library("later").await?;
    assert!(
        card(&later_before, &quest).is_none(),
        "later has not accepted yet"
    );

    platform
        .controller
        .register(&away_deployment, legacy_server())?;
    platform
        .controller
        .acquire(&away_deployment, "gift-server", now())?;
    ok(web.member(
        "operator",
        Method::DELETE,
        &format!("/api/operator/visits/{visit}"),
    ))
    .await?;
    assert_eq!(
        platform.controller.snapshot().games[&away_deployment].phase,
        Phase::Starting,
        "ending a visit must not stop an accepted gift's server"
    );
    let resumed = web.library("visitor").await?;
    assert!(
        card(&resumed, &quest).is_some(),
        "ending a visit keeps the gift"
    );
    assert_eq!(author(&resumed, &quest), "Infuser Community");
    let gift_launch = web.launch("visitor", &quest).await?;
    let gift_context = ok(gift_launch.call(Method::GET, "/_infuser/context")).await?;
    assert!(gift_context["visit"].is_null());

    let side_visit = ok(web
        .member("operator", Method::POST, "/api/operator/visits")
        .json(&json!({"name":"Side","host_group":"away","participants":[operator_id],"games":[side],"expires_at":now()+3600})))
    .await?["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let side_deployment = card(&web.library("visitor").await?, &side).unwrap()["deployment_id"]
        .as_str()
        .unwrap()
        .to_owned();
    platform
        .controller
        .register(&side_deployment, legacy_server())?;
    platform
        .controller
        .acquire(&side_deployment, "side-server", now())?;
    ok(web.member(
        "operator",
        Method::DELETE,
        &format!("/api/operator/visits/{side_visit}"),
    ))
    .await?;
    assert_eq!(
        platform.controller.snapshot().games[&side_deployment].phase,
        Phase::Stopping,
        "a visit-only server still stops when the visit ends"
    );
    assert!(card(&web.library("visitor").await?, &side).is_none());

    ok(web.member(
        "later",
        Method::POST,
        &format!("/api/admin/gifts/{quest_gift}/accept"),
    ))
    .await?;
    let later_library = web.library("later").await?;
    let later_card = card(&later_library, &quest).unwrap();
    assert!(later_card["reactions"].as_array().unwrap().is_empty());
    assert_ne!(later_card["deployment_id"], away_deployment);
    let later_deployment = later_card["deployment_id"].as_str().unwrap().to_owned();

    ok(web.member(
        "visitor",
        Method::POST,
        &format!("/api/admin/gifts/{quest_gift}/remove"),
    ))
    .await?;
    assert!(card(&web.library("visitor").await?, &quest).is_none());
    assert!(platform.db.read()?.reactions.contains_key(&away_deployment));
    assert_eq!(
        platform.controller.snapshot().games[&away_deployment].phase,
        Phase::Stopping
    );
    assert!(card(&web.library("later").await?, &quest).is_some());

    ok(web.member(
        "operator",
        Method::DELETE,
        &format!("/api/operator/gifts/{quest_gift}"),
    ))
    .await?;
    assert!(card(&web.library("later").await?, &quest).is_none());
    assert!(card(&web.library("operator").await?, &quest).is_some());
    assert_eq!(author(&web.library("operator").await?, &quest), "Operator");
    let stored = platform.db.read()?;
    assert!(
        stored.reactions.contains_key(&away_deployment),
        "withdrawing keeps the receiving group's reactions"
    );
    assert!(stored.deployments.contains_key(&away_deployment));
    assert!(stored.deployments.contains_key(&later_deployment));
    drop(stored);

    let (gone, _) = web.publish("operator", "Gone").await?;
    let gone_gift = ok(web
        .member("operator", Method::POST, "/api/operator/gifts")
        .json(&json!({"app": gone})))
    .await?["id"]
        .as_str()
        .unwrap()
        .to_owned();
    ok(web.member(
        "visitor",
        Method::POST,
        &format!("/api/admin/gifts/{gone_gift}/accept"),
    ))
    .await?;
    let title = card(&web.library("operator").await?, &gone).unwrap()["title"]
        .as_str()
        .unwrap()
        .to_owned();
    ok(web
        .member(
            "operator",
            Method::PUT,
            &format!("/api/admin/apps/{gone}/visibility"),
        )
        .json(&json!({"listed": false})))
    .await?;
    assert!(card(&web.library("visitor").await?, &gone).is_none());
    ok(web
        .member(
            "operator",
            Method::POST,
            &format!("/api/admin/apps/{gone}/deletion"),
        )
        .json(&json!({"confirm": title})))
    .await?;
    let after_delete = platform.db.read()?;
    assert!(
        after_delete
            .gifts
            .gifts
            .values()
            .all(|gift| gift.app != gone)
    );
    assert!(
        after_delete
            .gifts
            .gifts
            .values()
            .any(|gift| gift.app == side)
    );
    drop(after_delete);
    assert!(card(&web.library("visitor").await?, &gone).is_none());
    assert!(card(&web.library("operator").await?, &gone).is_none());
    Ok(())
}

#[tokio::test]
async fn gifts_stay_behind_the_config_flag() -> Result<()> {
    let mut cfg: Config = toml::from_str(
        "[controller]\nstate_dir=\"/tmp/infuser-gifts-flag\"\nauth_url=\"http://127.0.0.1:9/auth\"\nprivate_groups=true\nvisits=true\ngifts=true\n",
    )?;
    cfg.controller.visits = false;
    let error = cfg.validate().unwrap_err();
    assert!(
        error.to_string().contains("gifts require visits"),
        "{error}"
    );

    let (_tmp, _platform, url, _server, _auth) = boot(false).await?;
    let web = Web {
        url,
        http: Client::new(),
    };
    let (status, body) = status_of(
        web.member("operator", Method::POST, "/api/operator/gifts")
            .json(&json!({"app": "game-quest"})),
    )
    .await?;
    assert_eq!(status, 409, "{body}");

    let tmp = tempfile::tempdir()?;
    let cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\nauth_url=\"http://127.0.0.1:9/auth\"\ndisk_reserve_mb=64\nprivate_groups=true\nvisits=true\ngifts=true",
        tmp.path()
    ))?;
    let controller = Arc::new(Controller::open(
        cfg.clone(),
        Arc::new(Docker {
            settings: cfg.controller.clone(),
        }),
    )?);
    let opened = portal::Platform::open(controller.clone())?;
    opened.db.edit(|data| {
        data.gifts.gifts.insert(
            "0123456789abcdef0123456789abcdef".into(),
            Gift {
                app: "game-quest".into(),
                by: "operator@example.com".into(),
                created: 1,
                withdrawn: false,
            },
        );
        Ok(())
    })?;
    drop(opened);
    drop(controller);
    let off: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\nauth_url=\"http://127.0.0.1:9/auth\"\ndisk_reserve_mb=64\nprivate_groups=true\nvisits=true\ngifts=false",
        tmp.path()
    ))?;
    let error = match portal::Platform::open(Arc::new(Controller::open(
        off.clone(),
        Arc::new(Docker {
            settings: off.controller.clone(),
        }),
    )?)) {
        Err(error) => error,
        Ok(_) => anyhow::bail!("gifts flag off should refuse to start"),
    };
    assert!(
        error.to_string().contains("keep controller.gifts"),
        "{error}"
    );
    Ok(())
}
