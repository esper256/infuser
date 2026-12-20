//! Unpublished betas are an explicit opt-in. A normal publish stays public.
use anyhow::{Result, ensure};
use axum::{
    Router,
    http::{HeaderMap, StatusCode},
    routing::get,
};
use infuser::{config::Config, controller::Controller, docker::Docker, platform, portal};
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

struct Fixture {
    url: String,
    http: Client,
}

impl Fixture {
    fn member(&self, who: &str, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.url))
            .header("host", "games.example.com")
            .header("cookie", format!("member={who}"))
            .header("origin", "https://games.example.com")
    }
    fn key(&self, key: &str, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.url))
            .header("host", "games.example.com")
            .bearer_auth(key)
    }
    async fn send(&self, request: RequestBuilder) -> Result<(u16, Value)> {
        let response = request.send().await?;
        let status = response.status().as_u16();
        let text = response.text().await?;
        let body = serde_json::from_str(&text).unwrap_or(json!({"raw": text}));
        Ok((status, body))
    }
    async fn publish(
        &self,
        who: &str,
        title: &str,
        build: &str,
        marker: &str,
        beta: bool,
    ) -> Result<(String, String, Value)> {
        self.publish_cloud(who, title, build, marker, beta, false)
            .await
    }
    async fn publish_cloud(
        &self,
        who: &str,
        title: &str,
        build: &str,
        marker: &str,
        beta: bool,
        cloud: bool,
    ) -> Result<(String, String, Value)> {
        let (status, setup) = self
            .send(
                self.member(who, Method::POST, "/api/my-games")
                    .json(&json!({"title": title})),
            )
            .await?;
        ensure!(status == 200, "reserve {title}: {status} {setup}");
        let app = setup["app_id"].as_str().unwrap().to_owned();
        let code = setup["setup_code"]
            .as_str()
            .unwrap()
            .strip_prefix("infuser_setup_")
            .unwrap();
        let (status, claim) = self
            .send(
                self.key("", Method::POST, "/api/publisher/claim")
                    .json(&json!({"token": code, "app_id": app})),
            )
            .await?;
        ensure!(status == 200, "claim {title}: {status} {claim}");
        let key = claim["token"].as_str().unwrap().to_owned();
        let base = format!("/api/publisher/apps/{app}/builds/{build}");
        let mut manifest = json!({
            "schema_version":1,"app_id":app,"title":title,"play_modes":["solo"],"solo_runtime":"client_only"
        });
        if cloud {
            manifest["cloud_saves"] = json!({"groups":[{"id":"campaign","label":"Adventure","files":[{"path":"progress.json","format":"json"},{"path":"inventory.json","format":"json"}]}]});
        }
        let (status, created) = self
            .send(
                self.key(&key, Method::PUT, &base)
                    .json(&json!({"manifest": manifest})),
            )
            .await?;
        ensure!(status == 200, "build {title}: {status} {created}");
        let page = format!("<script type=module src=\"/_infuser/sdk.js\"></script>{marker}");
        let (status, uploaded) = self
            .send(
                self.key(&key, Method::PUT, &format!("{base}/files/index.html"))
                    .body(page),
            )
            .await?;
        ensure!(status == 200, "upload {title}: {status} {uploaded}");
        let mut body = json!({"listed": true});
        if beta {
            body["beta"] = json!(true);
        }
        let (status, published) = self
            .send(
                self.key(&key, Method::POST, &format!("{base}/publish"))
                    .json(&body),
            )
            .await?;
        ensure!(
            status == 200,
            "publish {title} beta={beta}: {status} {published}"
        );
        Ok((app, key, published))
    }
    async fn library(&self, who: &str) -> Result<Value> {
        let (status, body) = self
            .send(self.member(who, Method::GET, "/api/library"))
            .await?;
        ensure!(status == 200, "library {who}: {status} {body}");
        Ok(body)
    }
    async fn open_page(&self, who: &str, app: &str, beta: bool) -> Result<(String, String)> {
        let (status, launch) = self
            .send(
                self.member(who, Method::POST, &format!("/api/apps/{app}/launch"))
                    .json(&json!({"beta": beta})),
            )
            .await?;
        ensure!(status == 200, "launch {who} {app}: {status} {launch}");
        let link = reqwest::Url::parse(launch["url"].as_str().unwrap())?;
        let game_host = link.host_str().unwrap().to_owned();
        let ticket = link
            .fragment()
            .unwrap()
            .strip_prefix("infuser=")
            .unwrap()
            .to_owned();
        let exchanged = self
            .http
            .post(format!("{}/_infuser/session", self.url))
            .header("host", &game_host)
            .header("origin", format!("https://{game_host}"))
            .json(&json!({"token": ticket}))
            .send()
            .await?;
        ensure!(exchanged.status() == 200, "exchange {}", exchanged.status());
        let cookie = exchanged
            .headers()
            .get("set-cookie")
            .unwrap()
            .to_str()?
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let page = self
            .http
            .get(format!("{}/", self.url))
            .header("host", &game_host)
            .header("cookie", &cookie)
            .send()
            .await?
            .text()
            .await?;
        Ok((game_host, page))
    }
    async fn session(&self, who: &str, app: &str, beta: bool) -> Result<(String, String)> {
        let (status, launch) = self
            .send(
                self.member(who, Method::POST, &format!("/api/apps/{app}/launch"))
                    .json(&json!({"beta": beta})),
            )
            .await?;
        ensure!(status == 200, "session {who} {app}: {status} {launch}");
        let link = reqwest::Url::parse(launch["url"].as_str().unwrap())?;
        let game_host = link.host_str().unwrap().to_owned();
        let ticket = link
            .fragment()
            .unwrap()
            .strip_prefix("infuser=")
            .unwrap()
            .to_owned();
        let exchanged = self
            .http
            .post(format!("{}/_infuser/session", self.url))
            .header("host", &game_host)
            .header("origin", format!("https://{game_host}"))
            .json(&json!({"token": ticket}))
            .send()
            .await?;
        ensure!(exchanged.status() == 200, "exchange {}", exchanged.status());
        let cookie = exchanged
            .headers()
            .get("set-cookie")
            .unwrap()
            .to_str()?
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        Ok((game_host, cookie))
    }
}

fn card<'a>(library: &'a Value, id: &str) -> Option<&'a Value> {
    library["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|app| app["id"] == id)
}

struct Lab {
    _temp: tempfile::TempDir,
    _auth: Running,
    _server: Running,
    cfg: Config,
    platform: portal::Platform,
    fx: Fixture,
}

async fn lab() -> Result<Lab> {
    let temp = tempfile::tempdir()?;
    let (auth, auth_task) = serve(Router::new().route(
        "/auth",
        get(|h: HeaderMap| async move {
            let email = match h.get("cookie").and_then(|v| v.to_str().ok()) {
                Some("member=uploader") => "uploader@example.com",
                Some("member=friend") => "friend@example.com",
                Some("member=kid") => "kid@example.com",
                Some("member=admin") => "admin@example.com",
                _ => "",
            };
            (
                if email.is_empty() {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::ACCEPTED
                },
                [
                    ("X-Auth-Request-Email", email),
                    ("X-Auth-Request-User", email),
                ],
            )
        }),
    ))
    .await?;
    let cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\nauth_url={:?}\ndisk_reserve_mb=64\nprivate_groups=true\ngifts=true\nvisits=true",
        temp.path().display().to_string(),
        format!("{auth}/auth")
    ))?;
    platform::member(&cfg, "uploader@example.com", "Uploader", false, true)?;
    platform::member(&cfg, "friend@example.com", "Friend", false, true)?;
    platform::member(&cfg, "kid@example.com", "Kid", false, true)?;
    platform::member(&cfg, "admin@example.com", "Admin", true, true)?;
    let p = portal::Platform::open(Arc::new(Controller::open(
        cfg.clone(),
        Arc::new(Docker {
            settings: cfg.controller.clone(),
        }),
    )?))?;
    p.db.edit(|d| {
        d.members
            .get_mut("kid@example.com")
            .unwrap()
            .limited_communication = true;
        d.groups.operators.insert("admin@example.com".into());
        Ok(())
    })?;
    p.db.connection.lock().unwrap().execute(
        "INSERT INTO push_subscriptions(endpoint,email,private_group,subscription,updated) VALUES(?1,?2,'home','{}',1)",
        ["https://push.example.test/kid", "kid@example.com"],
    )?;
    let (url, server) = serve(portal::router(p.clone())).await?;
    Ok(Lab {
        _temp: temp,
        _auth: auth_task,
        _server: server,
        cfg,
        platform: p,
        fx: Fixture {
            url,
            http: Client::new(),
        },
    })
}

#[tokio::test]
async fn unpublished_beta_stays_private_until_promoted_or_discarded() -> Result<()> {
    let lab = lab().await?;
    let fx = &lab.fx;
    let p = &lab.platform;

    let (status, _) = fx
        .send(fx.key("nope", Method::GET, "/api/publisher/capabilities"))
        .await?;
    ensure!(status == 401, "capabilities without a token: {status}");
    let (pond, pond_key, pond_publish) = fx
        .publish("uploader", "Public Pond", "live", "LIVE-BUILD", false)
        .await?;
    ensure!(
        pond_publish["state"] == "published",
        "default publish changed: {pond_publish}"
    );
    let (status, caps) = fx
        .send(fx.key(&pond_key, Method::GET, "/api/publisher/capabilities"))
        .await?;
    ensure!(
        status == 200 && caps["unpublished_beta"]["version"] == 1,
        "{caps}"
    );
    let friend = fx.library("friend").await?;
    let pond_card = card(&friend, &pond).unwrap();
    ensure!(pond_card["build"] == "live", "{pond_card}");
    ensure!(pond_card["preview"] == false, "{pond_card}");
    ensure!(
        pond_card["beta"].is_null(),
        "beta leaked onto a normal game"
    );
    let (_host, page) = fx.open_page("friend", &pond, false).await?;
    ensure!(
        page.contains("LIVE-BUILD"),
        "friend could not play the normal game"
    );

    let (secret, secret_key, secret_publish) = fx
        .publish("uploader", "Secret Pond", "one", "SECRET-BUILD", true)
        .await?;
    ensure!(secret_publish["state"] == "beta", "{secret_publish}");
    let slug = secret_publish["slug"].as_str().unwrap();
    let (status, state) = fx
        .send(fx.key(
            &secret_key,
            Method::GET,
            &format!("/api/publisher/apps/{secret}/builds/one"),
        ))
        .await?;
    ensure!(
        status == 200 && state["publication_state"] == "beta",
        "{state}"
    );
    for who in ["friend", "kid"] {
        let library = fx.library(who).await?;
        ensure!(
            card(&library, &secret).is_none(),
            "{who} can see the beta: {library}"
        );
        let (status, body) = fx
            .send(fx.member(who, Method::GET, &format!("/api/games/{slug}")))
            .await?;
        ensure!(
            status == 404,
            "{who} resolved the beta link: {status} {body}"
        );
        let (status, body) = fx
            .send(
                fx.member(who, Method::POST, &format!("/api/apps/{secret}/launch"))
                    .json(&json!({})),
            )
            .await?;
        ensure!(status == 404, "{who} launched the beta: {status} {body}");
        let (status, body) = fx
            .send(
                fx.member(who, Method::POST, &format!("/api/apps/{secret}/launch"))
                    .json(&json!({"beta": true})),
            )
            .await?;
        ensure!(status == 404, "{who} forced a beta launch: {status} {body}");
        let (status, body) = fx
            .send(
                fx.member(who, Method::PUT, &format!("/api/apps/{secret}/reaction"))
                    .json(&json!({"emoji": "⭐", "text": "hello"})),
            )
            .await?;
        ensure!(status == 404, "{who} reacted to the beta: {status} {body}");
    }
    let (status, gift) = fx
        .send(
            fx.member("admin", Method::POST, "/api/admin/gifts")
                .json(&json!({"app": secret})),
        )
        .await?;
    ensure!(status == 422, "beta could be gifted: {status} {gift}");
    let (status, visits) = fx
        .send(fx.member("admin", Method::GET, "/api/operator/visits"))
        .await?;
    ensure!(status == 200, "visits {status} {visits}");
    ensure!(
        !visits["games"]
            .as_array()
            .unwrap()
            .iter()
            .any(|game| game["id"] == secret),
        "beta listed for visits: {visits}"
    );
    let (status, gifts) = fx
        .send(fx.member("admin", Method::GET, "/api/operator/gifts"))
        .await?;
    ensure!(status == 200, "gifts {status} {gifts}");
    ensure!(
        !gifts["games"]
            .as_array()
            .unwrap()
            .iter()
            .any(|game| game["id"] == secret),
        "beta listed for gifts: {gifts}"
    );
    let notices: i64 = p.db.connection.lock().unwrap().query_row(
        "SELECT COUNT(*) FROM push_outbox",
        [],
        |row| row.get(0),
    )?;
    let chats: i64 = p.db.connection.lock().unwrap().query_row(
        "SELECT COUNT(*) FROM library_chat",
        [],
        |row| row.get(0),
    )?;
    ensure!(
        notices == 0 && chats == 0,
        "beta notified someone: push {notices} chat {chats}"
    );

    let mine = fx.library("uploader").await?;
    let secret_card = card(&mine, &secret).expect("uploader cannot see the beta");
    ensure!(secret_card["preview"] == false, "{secret_card}");
    ensure!(secret_card["beta"]["build"] == "one", "{secret_card}");
    ensure!(
        secret_card["title"] == "Secret Pond",
        "uploader card: {secret_card}"
    );
    let (status, guest) = fx
        .send(
            fx.member(
                "uploader",
                Method::POST,
                &format!("/api/apps/{secret}/launch"),
            )
            .json(&json!({"guest": true})),
        )
        .await?;
    ensure!(status == 403, "guest beta play: {status} {guest}");
    let (secret_host, secret_page) = fx.open_page("uploader", &secret, false).await?;
    ensure!(
        secret_page.contains("SECRET-BUILD"),
        "uploader could not play the beta"
    );
    let leaked = fx
        .http
        .get(format!("{}/", fx.url))
        .header("host", &secret_host)
        .header("cookie", "member=friend")
        .send()
        .await?
        .text()
        .await?;
    ensure!(
        !leaked.contains("SECRET-BUILD"),
        "direct play host returned the beta to someone else"
    );
    let admin = fx.library("admin").await?;
    ensure!(
        card(&admin, &secret).is_none(),
        "admin library shows a new beta: {admin}"
    );

    let (status, beta_save) = fx
        .send(
            fx.member(
                "uploader",
                Method::POST,
                &format!("/api/apps/{secret}/launch"),
            )
            .json(&json!({})),
        )
        .await?;
    ensure!(status == 200, "{beta_save}");
    let beta_link = reqwest::Url::parse(beta_save["url"].as_str().unwrap())?;
    let beta_host = beta_link.host_str().unwrap().to_owned();
    let beta_ticket = beta_link
        .fragment()
        .unwrap()
        .strip_prefix("infuser=")
        .unwrap()
        .to_owned();
    let beta_exchange = fx
        .http
        .post(format!("{}/_infuser/session", fx.url))
        .header("host", &beta_host)
        .header("origin", format!("https://{beta_host}"))
        .json(&json!({"token": beta_ticket}))
        .send()
        .await?;
    let beta_cookie = beta_exchange
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()?
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let (status, saved) = fx
        .send(
            fx.http
                .put(format!("{}/_infuser/saves/progress", fx.url))
                .header("host", &beta_host)
                .header("origin", format!("https://{beta_host}"))
                .header("cookie", &beta_cookie)
                .json(&json!({"version": 0, "data": {"mark": "beta-only"}})),
        )
        .await?;
    ensure!(status == 200, "beta save {status} {saved}");

    let (status, promoted) = fx
        .send(
            fx.key(
                &secret_key,
                Method::POST,
                &format!("/api/publisher/apps/{secret}/builds/one/publish"),
            )
            .json(&json!({"listed": true})),
        )
        .await?;
    ensure!(
        status == 200 && promoted["state"] == "published",
        "promote: {status} {promoted}"
    );
    let friend = fx.library("friend").await?;
    let shared = card(&friend, &secret).expect("promoted game is still hidden");
    ensure!(
        shared["preview"] == false && shared["build"] == "one",
        "{shared}"
    );
    let kid = fx.library("kid").await?;
    ensure!(
        card(&kid, &secret).is_some(),
        "kid cannot see the promoted game"
    );
    let (_host, promoted_page) = fx.open_page("uploader", &secret, false).await?;
    ensure!(promoted_page.contains("SECRET-BUILD"), "{promoted_page}");
    let promoted_link_host = {
        let (status, launch) = fx
            .send(
                fx.member(
                    "uploader",
                    Method::POST,
                    &format!("/api/apps/{secret}/launch"),
                )
                .json(&json!({})),
            )
            .await?;
        ensure!(status == 200, "{launch}");
        let link = reqwest::Url::parse(launch["url"].as_str().unwrap())?;
        link.host_str().unwrap().to_owned()
    };
    let ticket = {
        let (status, launch) = fx
            .send(
                fx.member(
                    "uploader",
                    Method::POST,
                    &format!("/api/apps/{secret}/launch"),
                )
                .json(&json!({})),
            )
            .await?;
        ensure!(status == 200, "{launch}");
        let link = reqwest::Url::parse(launch["url"].as_str().unwrap())?;
        link.fragment()
            .unwrap()
            .strip_prefix("infuser=")
            .unwrap()
            .to_owned()
    };
    let exchanged = fx
        .http
        .post(format!("{}/_infuser/session", fx.url))
        .header("host", &promoted_link_host)
        .header("origin", format!("https://{promoted_link_host}"))
        .json(&json!({"token": ticket}))
        .send()
        .await?;
    let cookie = exchanged
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()?
        .split(';')
        .next()
        .unwrap();
    let (status, after) = fx
        .send(
            fx.http
                .get(format!("{}/_infuser/saves/progress", fx.url))
                .header("host", &promoted_link_host)
                .header("origin", format!("https://{promoted_link_host}"))
                .header("cookie", cookie),
        )
        .await?;
    ensure!(status == 200, "promoted save read {status} {after}");
    ensure!(
        after["data"].is_null() || after["data"]["mark"] != "beta-only",
        "beta cloud save was copied onto the published game: {after}"
    );

    let (draft, draft_key, draft_publish) = fx
        .publish("uploader", "Draft Pond", "one", "DRAFT-BUILD", true)
        .await?;
    ensure!(draft_publish["state"] == "beta", "{draft_publish}");
    let draft_slug = draft_publish["slug"].as_str().unwrap().to_owned();
    let (status, discarded) = fx
        .send(fx.key(
            &draft_key,
            Method::DELETE,
            &format!("/api/publisher/apps/{draft}/beta"),
        ))
        .await?;
    ensure!(status == 200, "discard {status} {discarded}");
    for who in ["uploader", "friend", "admin", "kid"] {
        let library = fx.library(who).await?;
        ensure!(
            card(&library, &draft).is_none(),
            "{who} still sees the discarded beta"
        );
        let (status, _) = fx
            .send(fx.member(who, Method::GET, &format!("/api/games/{draft_slug}")))
            .await?;
        ensure!(status == 404, "{who} opened the discarded link");
    }

    let (status, update) = fx
        .send(fx.key(&pond_key, Method::PUT, &format!("/api/publisher/apps/{pond}/builds/next")).json(&json!({"manifest":{
            "schema_version":1,"app_id":pond,"title":"Public Pond","play_modes":["solo"],"solo_runtime":"client_only"
        }})))
        .await?;
    ensure!(status == 200, "next build {status} {update}");
    let (status, uploaded) = fx
        .send(
            fx.key(
                &pond_key,
                Method::PUT,
                &format!("/api/publisher/apps/{pond}/builds/next/files/index.html"),
            )
            .body("<script type=module src=\"/_infuser/sdk.js\"></script>NEXT-BUILD"),
        )
        .await?;
    ensure!(status == 200, "next upload {status} {uploaded}");
    let (status, held) = fx
        .send(
            fx.key(
                &pond_key,
                Method::POST,
                &format!("/api/publisher/apps/{pond}/builds/next/publish"),
            )
            .json(&json!({"beta": true})),
        )
        .await?;
    ensure!(
        status == 200 && held["state"] == "beta",
        "hold update: {status} {held}"
    );
    let friend = fx.library("friend").await?;
    let still = card(&friend, &pond).unwrap();
    ensure!(
        still["build"] == "live" && still["beta"].is_null(),
        "update leaked: {still}"
    );
    let admin = fx.library("admin").await?;
    let admin_pond = card(&admin, &pond).unwrap();
    ensure!(
        admin_pond["build"] == "live" && admin_pond["beta"].is_null(),
        "admin saw the unpublished update: {admin_pond}"
    );
    let (_host, friend_page) = fx.open_page("friend", &pond, false).await?;
    ensure!(
        friend_page.contains("LIVE-BUILD") && !friend_page.contains("NEXT-BUILD"),
        "friend played the beta update"
    );
    let (status, forced) = fx
        .send(
            fx.member("friend", Method::POST, &format!("/api/apps/{pond}/launch"))
                .json(&json!({"beta": true})),
        )
        .await?;
    ensure!(
        status == 404,
        "friend forced the update beta: {status} {forced}"
    );
    let mine = fx.library("uploader").await?;
    let mine_pond = card(&mine, &pond).unwrap();
    ensure!(
        mine_pond["build"] == "live" && mine_pond["beta"]["build"] == "next",
        "uploader beta update: {mine_pond}"
    );
    let (_host, next_page) = fx.open_page("uploader", &pond, true).await?;
    ensure!(
        next_page.contains("NEXT-BUILD"),
        "uploader could not play the beta update"
    );

    let (status, live_launch) = fx
        .send(
            fx.member(
                "uploader",
                Method::POST,
                &format!("/api/apps/{pond}/launch"),
            )
            .json(&json!({})),
        )
        .await?;
    ensure!(status == 200, "{live_launch}");
    let live_link = reqwest::Url::parse(live_launch["url"].as_str().unwrap())?;
    let live_host = live_link.host_str().unwrap().to_owned();
    let live_ticket = live_link
        .fragment()
        .unwrap()
        .strip_prefix("infuser=")
        .unwrap();
    let live_exchange = fx
        .http
        .post(format!("{}/_infuser/session", fx.url))
        .header("host", &live_host)
        .header("origin", format!("https://{live_host}"))
        .json(&json!({"token": live_ticket}))
        .send()
        .await?;
    let live_cookie = live_exchange
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()?
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let (status, live_saved) = fx
        .send(
            fx.http
                .put(format!("{}/_infuser/saves/progress", fx.url))
                .header("host", &live_host)
                .header("origin", format!("https://{live_host}"))
                .header("cookie", &live_cookie)
                .json(&json!({"version": 0, "data": {"mark": "published"}})),
        )
        .await?;
    ensure!(status == 200, "published save {status} {live_saved}");
    let (status, next_launch) = fx
        .send(
            fx.member(
                "uploader",
                Method::POST,
                &format!("/api/apps/{pond}/launch"),
            )
            .json(&json!({"beta": true})),
        )
        .await?;
    ensure!(status == 200, "{next_launch}");
    let next_link = reqwest::Url::parse(next_launch["url"].as_str().unwrap())?;
    let next_host = next_link.host_str().unwrap().to_owned();
    ensure!(
        next_host != live_host,
        "beta play reused the published origin"
    );
    let next_ticket = next_link
        .fragment()
        .unwrap()
        .strip_prefix("infuser=")
        .unwrap();
    let next_exchange = fx
        .http
        .post(format!("{}/_infuser/session", fx.url))
        .header("host", &next_host)
        .header("origin", format!("https://{next_host}"))
        .json(&json!({"token": next_ticket}))
        .send()
        .await?;
    let next_cookie = next_exchange
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()?
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let (status, next_saved) = fx
        .send(
            fx.http
                .put(format!("{}/_infuser/saves/progress", fx.url))
                .header("host", &next_host)
                .header("origin", format!("https://{next_host}"))
                .header("cookie", &next_cookie)
                .json(&json!({"version": 0, "data": {"mark": "beta-update"}})),
        )
        .await?;
    ensure!(status == 200, "beta update save {status} {next_saved}");
    let (status, live_again) = fx
        .send(
            fx.http
                .get(format!("{}/_infuser/saves/progress", fx.url))
                .header("host", &live_host)
                .header("origin", format!("https://{live_host}"))
                .header("cookie", &live_cookie),
        )
        .await?;
    ensure!(
        status == 200 && live_again["data"]["mark"] == "published",
        "beta save changed the published save: {live_again}"
    );
    let (status, released) = fx
        .send(
            fx.key(
                &pond_key,
                Method::POST,
                &format!("/api/publisher/apps/{pond}/builds/next/publish"),
            )
            .json(&json!({"listed": true})),
        )
        .await?;
    ensure!(
        status == 200 && released["state"] == "published",
        "{released}"
    );
    let friend = fx.library("friend").await?;
    ensure!(card(&friend, &pond).unwrap()["build"] == "next", "{friend}");
    let (_host, released_page) = fx.open_page("friend", &pond, false).await?;
    ensure!(
        released_page.contains("NEXT-BUILD"),
        "promoted update did not become the live game"
    );
    let beta_rows: i64 = p.db.connection.lock().unwrap().query_row(
        "SELECT COUNT(*) FROM saves WHERE app LIKE '%#beta'",
        [],
        |row| row.get(0),
    )?;
    ensure!(beta_rows == 0, "beta cloud saves were kept after promote");
    Ok(())
}

#[tokio::test]
async fn a_hidden_live_game_stays_hidden_when_an_update_beta_is_held() -> Result<()> {
    let lab = lab().await?;
    let fx = &lab.fx;
    let (pond, key, _) = fx
        .publish("uploader", "Hidden Pond", "live", "LIVE", false)
        .await?;
    let (status, hidden) = fx
        .send(
            fx.member(
                "admin",
                Method::PUT,
                &format!("/api/admin/apps/{pond}/visibility"),
            )
            .json(&json!({"listed": false})),
        )
        .await?;
    ensure!(status == 200 && hidden["listed"] == false, "{hidden}");
    let (status, created) = fx
        .send(fx.key(&key, Method::PUT, &format!("/api/publisher/apps/{pond}/builds/next")).json(&json!({"manifest":{
            "schema_version":1,"app_id":pond,"title":"Hidden Pond","play_modes":["solo"],"solo_runtime":"client_only"
        }})))
        .await?;
    ensure!(status == 200, "{created}");
    let (status, _) = fx
        .send(
            fx.key(
                &key,
                Method::PUT,
                &format!("/api/publisher/apps/{pond}/builds/next/files/index.html"),
            )
            .body("<script type=module src=\"/_infuser/sdk.js\"></script>NEXT"),
        )
        .await?;
    ensure!(status == 200, "upload {status}");
    let (status, held) = fx
        .send(
            fx.key(
                &key,
                Method::POST,
                &format!("/api/publisher/apps/{pond}/builds/next/publish"),
            )
            .json(&json!({"beta": true})),
        )
        .await?;
    ensure!(status == 200 && held["state"] == "beta", "{held}");
    for who in ["uploader", "friend"] {
        let library = fx.library(who).await?;
        ensure!(
            card(&library, &pond).is_none(),
            "{who} sees the hidden game"
        );
        for beta in [false, true] {
            let (status, body) = fx
                .send(
                    fx.member(who, Method::POST, &format!("/api/apps/{pond}/launch"))
                        .json(&json!({"beta": beta})),
                )
                .await?;
            ensure!(
                status == 404,
                "{who} beta={beta} launched it: {status} {body}"
            );
        }
    }
    let admin = fx.library("admin").await?;
    let card = card(&admin, &pond).expect("admin still sees the hidden live game");
    ensure!(
        card["preview"] == true && card["build"] == "live" && card["beta"].is_null(),
        "{card}"
    );
    let (status, launch) = fx
        .send(
            fx.member("admin", Method::POST, &format!("/api/apps/{pond}/launch"))
                .json(&json!({"beta": true})),
        )
        .await?;
    ensure!(
        status == 404,
        "admin played the held update: {status} {launch}"
    );
    Ok(())
}

#[tokio::test]
async fn showing_a_new_beta_in_the_library_is_refused() -> Result<()> {
    let lab = lab().await?;
    let fx = &lab.fx;
    let (secret, _, _) = fx
        .publish("uploader", "Shelf Pond", "one", "BETA", true)
        .await?;
    let (status, body) = fx
        .send(
            fx.member(
                "admin",
                Method::PUT,
                &format!("/api/admin/apps/{secret}/visibility"),
            )
            .json(&json!({"listed": true})),
        )
        .await?;
    ensure!(status == 409, "show game accepted a beta: {status} {body}");
    ensure!(
        matches!(
            lab.platform.db.read()?.beta_kind(&secret),
            platform::BetaKind::New
        ),
        "showing the game cleared the beta"
    );
    let (host, cookie) = fx.session("uploader", &secret, false).await?;
    let (status, saved) = fx
        .send(
            fx.http
                .put(format!("{}/_infuser/saves/progress", fx.url))
                .header("host", &host)
                .header("origin", format!("https://{host}"))
                .header("cookie", &cookie)
                .json(&json!({"version": 0, "data": {"mark": "beta"}})),
        )
        .await?;
    ensure!(status == 200, "{saved}");
    let bucket: i64 = lab.platform.db.connection.lock().unwrap().query_row(
        "SELECT COUNT(*) FROM saves WHERE app LIKE '%#beta'",
        [],
        |row| row.get(0),
    )?;
    ensure!(bucket == 1, "owner play left the private save bucket");
    Ok(())
}

#[tokio::test]
async fn admins_and_operators_cannot_see_or_play_a_new_beta() -> Result<()> {
    let lab = lab().await?;
    let fx = &lab.fx;
    let (secret, _, published) = fx
        .publish("uploader", "Private Pond", "one", "BETA", true)
        .await?;
    let slug = published["slug"].as_str().unwrap();
    for who in ["admin", "friend"] {
        let library = fx.library(who).await?;
        ensure!(
            card(&library, &secret).is_none(),
            "{who} library: {library}"
        );
        let (status, _) = fx
            .send(fx.member(who, Method::GET, &format!("/api/games/{slug}")))
            .await?;
        ensure!(status == 404, "{who} resolved the slug");
        let (status, body) = fx
            .send(
                fx.member(who, Method::POST, &format!("/api/apps/{secret}/launch"))
                    .json(&json!({})),
            )
            .await?;
        ensure!(status == 404, "{who} launch {status} {body}");
    }
    let (status, inspected) = fx
        .send(
            fx.member("admin", Method::GET, "/api/library")
                .header("x-infuser-inspect-group", "home"),
        )
        .await?;
    ensure!(status == 200, "{inspected}");
    ensure!(
        card(&inspected, &secret).is_none(),
        "inspection shows the beta"
    );
    let preview = platform::preview(&lab.cfg, &secret, "admin@example.com", None);
    ensure!(preview.is_err(), "operator preview opened the beta");
    let (status, games) = fx
        .send(fx.member("admin", Method::GET, "/api/admin/games"))
        .await?;
    ensure!(status == 200, "{games}");
    ensure!(
        games["games"]
            .as_array()
            .unwrap()
            .iter()
            .all(|game| game["id"] != secret),
        "admin game list names someone else's beta: {games}"
    );
    let (own, _, _) = fx
        .publish("admin", "Admin Pond", "one", "OWN", true)
        .await?;
    let (status, games) = fx
        .send(fx.member("admin", Method::GET, "/api/admin/games"))
        .await?;
    ensure!(status == 200, "{games}");
    ensure!(
        games["games"]
            .as_array()
            .unwrap()
            .iter()
            .any(|game| game["id"] == own)
            && games["games"]
                .as_array()
                .unwrap()
                .iter()
                .all(|game| game["id"] != secret),
        "owner-admin list: {games}"
    );
    Ok(())
}

#[tokio::test]
async fn promoting_a_new_beta_still_checks_duplicate_titles() -> Result<()> {
    let lab = lab().await?;
    let fx = &lab.fx;
    let (_taken, _, _) = fx
        .publish("uploader", "Taken Pond", "live", "LIVE", false)
        .await?;
    let (fresh, key, held) = fx
        .publish("uploader", "Fresh Pond", "one", "BETA", true)
        .await?;
    ensure!(held["state"] == "beta", "{held}");
    lab.platform.db.edit(|d| {
        d.builds
            .get_mut(&format!("{fresh}/one"))
            .unwrap()
            .manifest
            .title = "Taken Pond".into();
        Ok(())
    })?;
    let (status, conflict) = fx
        .send(
            fx.key(
                &key,
                Method::POST,
                &format!("/api/publisher/apps/{fresh}/builds/one/publish"),
            )
            .json(&json!({"listed": true})),
        )
        .await?;
    ensure!(
        status == 409 && conflict["code"] == "duplicate_title",
        "promote skipped the title check: {status} {conflict}"
    );
    ensure!(
        matches!(
            lab.platform.db.read()?.beta_kind(&fresh),
            platform::BetaKind::New
        ),
        "a refused promote published the beta"
    );
    Ok(())
}

#[tokio::test]
async fn a_shared_server_cannot_be_held_as_a_beta() -> Result<()> {
    let lab = lab().await?;
    let fx = &lab.fx;
    let (status, setup) = fx
        .send(
            fx.member("uploader", Method::POST, "/api/my-games")
                .json(&json!({"title": "Server Pond"})),
        )
        .await?;
    ensure!(status == 200, "{setup}");
    let app = setup["app_id"].as_str().unwrap().to_owned();
    let code = setup["setup_code"]
        .as_str()
        .unwrap()
        .strip_prefix("infuser_setup_")
        .unwrap();
    let (status, claim) = fx
        .send(
            fx.key("", Method::POST, "/api/publisher/claim")
                .json(&json!({"token": code, "app_id": app})),
        )
        .await?;
    ensure!(status == 200, "{claim}");
    let key = claim["token"].as_str().unwrap().to_owned();
    let (status, created) = fx
        .send(fx.key(&key, Method::PUT, &format!("/api/publisher/apps/{app}/builds/one")).json(&json!({"manifest":{
            "schema_version":1,"app_id":app,"title":"Server Pond","play_modes":["solo"],"solo_runtime":"client_only"
        }})))
        .await?;
    ensure!(status == 200, "{created}");
    let (status, _) = fx
        .send(
            fx.key(
                &key,
                Method::PUT,
                &format!("/api/publisher/apps/{app}/builds/one/files/index.html"),
            )
            .body("<script type=module src=\"/_infuser/sdk.js\"></script>SERVER"),
        )
        .await?;
    ensure!(status == 200, "upload");
    let server: infuser::config::Game = serde_json::from_value(json!({
        "image": format!("sha256:{}", "ab".repeat(32)),
        "container_port": 8080
    }))?;
    lab.platform.db.edit(|d| {
        d.builds.get_mut(&format!("{app}/one")).unwrap().server = Some(server);
        Ok(())
    })?;
    let (status, body) = fx
        .send(
            fx.key(
                &key,
                Method::POST,
                &format!("/api/publisher/apps/{app}/builds/one/publish"),
            )
            .json(&json!({"beta": true})),
        )
        .await?;
    ensure!(status == 422, "server beta was accepted: {status} {body}");
    lab.platform.reconcile_publications()?;
    ensure!(
        !lab.platform
            .controller
            .snapshot()
            .published_games
            .contains_key(&app),
        "reconcile started a container for a beta"
    );
    Ok(())
}

#[tokio::test]
async fn discarding_a_beta_cancels_its_queued_promotion() -> Result<()> {
    let lab = lab().await?;
    let fx = &lab.fx;
    let (pond, key, _) = fx
        .publish("uploader", "Queued Pond", "live", "LIVE", false)
        .await?;
    let (status, _) = fx
        .send(fx.key(&key, Method::PUT, &format!("/api/publisher/apps/{pond}/builds/next")).json(&json!({"manifest":{
            "schema_version":1,"app_id":pond,"title":"Queued Pond","play_modes":["solo"],"solo_runtime":"client_only"
        }})))
        .await?;
    ensure!(status == 200, "build");
    let (status, _) = fx
        .send(
            fx.key(
                &key,
                Method::PUT,
                &format!("/api/publisher/apps/{pond}/builds/next/files/index.html"),
            )
            .body("<script type=module src=\"/_infuser/sdk.js\"></script>NEXT"),
        )
        .await?;
    ensure!(status == 200, "upload");
    let (status, held) = fx
        .send(
            fx.key(
                &key,
                Method::POST,
                &format!("/api/publisher/apps/{pond}/builds/next/publish"),
            )
            .json(&json!({"beta": true})),
        )
        .await?;
    ensure!(status == 200 && held["state"] == "beta", "{held}");
    lab.platform.db.edit(|d| {
        d.pending_promotions.insert(
            pond.clone(),
            platform::PendingPromotion {
                build: "next".into(),
                listed: true,
                queued_at: 1,
                allow_sdk_downgrade: false,
                failure: None,
            },
        );
        Ok(())
    })?;
    let (status, discarded) = fx
        .send(fx.key(
            &key,
            Method::DELETE,
            &format!("/api/publisher/apps/{pond}/beta"),
        ))
        .await?;
    ensure!(status == 200, "{discarded}");
    let data = lab.platform.db.read()?;
    ensure!(
        !data.pending_promotions.contains_key(&pond),
        "queued promote survived discard"
    );
    ensure!(
        data.apps[&pond].build == "live",
        "discard changed the live build"
    );
    ensure!(matches!(data.beta_kind(&pond), platform::BetaKind::None));
    Ok(())
}

#[tokio::test]
async fn peer_join_and_native_claim_are_refused_for_a_beta() -> Result<()> {
    let lab = lab().await?;
    let fx = &lab.fx;
    let (secret, _, _) = fx
        .publish("uploader", "Solo Pond", "one", "BETA", true)
        .await?;
    let (host, cookie) = fx.session("uploader", &secret, false).await?;
    let (status, body) = fx
        .send(
            fx.http
                .post(format!("{}/_infuser/peers", fx.url))
                .header("host", &host)
                .header("origin", format!("https://{host}"))
                .header("cookie", &cookie)
                .json(&json!({"connection_id": "peer-1", "create": true})),
        )
        .await?;
    ensure!(status == 403, "peer join accepted a beta: {status} {body}");
    let (status, play) = fx
        .send(
            fx.member(
                "uploader",
                Method::POST,
                &format!("/api/native/v1/play/{secret}"),
            )
            .json(&json!({"platform": "linux-x86_64"})),
        )
        .await?;
    ensure!(
        status == 403,
        "native play accepted a beta: {status} {play}"
    );
    lab.platform.db.native_edit(|_d, native| {
        native.devices.insert(
            platform::hash("device-token"),
            infuser::native::Device {
                email: "uploader@example.com".into(),
                created: infuser::controller::now(),
            },
        );
        native.requests.insert(
            platform::hash("request-id"),
            infuser::native::Play {
                deployment: None,
                visit: None,
                email: "uploader@example.com".into(),
                app: secret.clone(),
                build: "one".into(),
                platform: "linux-x86_64".into(),
                guest: false,
                expires: infuser::controller::now() + 600,
            },
        );
        Ok(())
    })?;
    let (status, claim) = fx
        .send(
            fx.key("device-token", Method::POST, "/api/native/v1/claim")
                .json(&json!({"request_id": "request-id", "platform": "linux-x86_64"})),
        )
        .await?;
    ensure!(
        status == 403,
        "native claim accepted a beta: {status} {claim}"
    );
    Ok(())
}

#[tokio::test]
async fn a_screenshot_from_a_beta_is_refused() -> Result<()> {
    let lab = lab().await?;
    let fx = &lab.fx;
    let (secret, _, _) = fx
        .publish("uploader", "Shot Pond", "one", "BETA", true)
        .await?;
    let (host, cookie) = fx.session("uploader", &secret, false).await?;
    let (status, body) = fx
        .send(
            fx.http
                .post(format!("{}/_infuser/screenshots", fx.url))
                .header("host", &host)
                .header("origin", format!("https://{host}"))
                .header("cookie", &cookie)
                .json(&json!({"id": "01234567-89ab-cdef-0123-456789abcdef", "image": "aa", "thumbnail": "bb"})),
        )
        .await?;
    ensure!(status == 403, "beta screenshot was stored: {status} {body}");
    let stored: i64 = lab.platform.db.connection.lock().unwrap().query_row(
        "SELECT COUNT(*) FROM screenshots WHERE app=?1",
        [&secret],
        |row| row.get(0),
    )?;
    ensure!(stored == 0, "beta screenshot landed on the live app");
    Ok(())
}

#[tokio::test]
async fn a_beta_cloud_checkpoint_stays_out_of_the_published_save() -> Result<()> {
    let lab = lab().await?;
    let fx = &lab.fx;
    let (pond, key, _) = fx
        .publish_cloud("uploader", "Save Pond", "live", "LIVE", false, true)
        .await?;
    let (live_host, live_cookie) = fx.session("uploader", &pond, false).await?;
    let commit = |host: &str, cookie: &str, id: &str, level: u64| {
        fx.http
            .post(format!("{}/_infuser/cloud/v1/groups/campaign", fx.url))
            .header("host", host)
            .header("origin", format!("https://{host}"))
            .header("cookie", cookie)
            .json(&json!({
                "commit_id": id,
                "expected_revision": null,
                "files": {"progress.json": {"level": level}, "inventory.json": {"items": []}},
                "summary": format!("level {level}")
            }))
    };
    let (status, saved) = fx
        .send(commit(
            &live_host,
            &live_cookie,
            "published-checkpoint-1",
            3,
        ))
        .await?;
    ensure!(status == 200 && saved["status"] == "saved", "{saved}");
    let (status, _) = fx
        .send(fx.key(&key, Method::PUT, &format!("/api/publisher/apps/{pond}/builds/next")).json(&json!({"manifest":{
            "schema_version":1,"app_id":pond,"title":"Save Pond","play_modes":["solo"],"solo_runtime":"client_only",
            "cloud_saves":{"groups":[{"id":"campaign","label":"Adventure","files":[{"path":"progress.json","format":"json"},{"path":"inventory.json","format":"json"}]}]}
        }})))
        .await?;
    ensure!(status == 200, "next build");
    let (status, _) = fx
        .send(
            fx.key(
                &key,
                Method::PUT,
                &format!("/api/publisher/apps/{pond}/builds/next/files/index.html"),
            )
            .body("<script type=module src=\"/_infuser/sdk.js\"></script>NEXT"),
        )
        .await?;
    ensure!(status == 200, "upload");
    let (status, held) = fx
        .send(
            fx.key(
                &key,
                Method::POST,
                &format!("/api/publisher/apps/{pond}/builds/next/publish"),
            )
            .json(&json!({"beta": true})),
        )
        .await?;
    ensure!(status == 200 && held["state"] == "beta", "{held}");
    let (beta_host, beta_cookie) = fx.session("uploader", &pond, true).await?;
    let (status, beta_saved) = fx
        .send(commit(&beta_host, &beta_cookie, "beta-checkpoint-1", 9))
        .await?;
    ensure!(
        status == 200 && beta_saved["status"] == "saved",
        "{beta_saved}"
    );
    let (status, live) = fx
        .send(
            fx.http
                .get(format!("{}/_infuser/cloud/v1/groups/campaign", fx.url))
                .header("host", &live_host)
                .header("origin", format!("https://{live_host}"))
                .header("cookie", &live_cookie),
        )
        .await?;
    ensure!(
        status == 200 && live["files"]["progress.json"]["level"] == 3,
        "beta checkpoint leaked: {live}"
    );
    let (status, released) = fx
        .send(
            fx.key(
                &key,
                Method::POST,
                &format!("/api/publisher/apps/{pond}/builds/next/publish"),
            )
            .json(&json!({"listed": true})),
        )
        .await?;
    ensure!(
        status == 200 && released["state"] == "published",
        "{released}"
    );
    let (host, cookie) = fx.session("uploader", &pond, false).await?;
    let (status, after) = fx
        .send(
            fx.http
                .get(format!("{}/_infuser/cloud/v1/groups/campaign", fx.url))
                .header("host", &host)
                .header("origin", format!("https://{host}"))
                .header("cookie", &cookie),
        )
        .await?;
    ensure!(
        status == 200 && after["files"]["progress.json"]["level"] == 3,
        "promote copied the beta checkpoint: {after}"
    );
    let left: i64 = lab.platform.db.connection.lock().unwrap().query_row(
        "SELECT COUNT(*) FROM cloud_heads WHERE app LIKE '%#beta'",
        [],
        |row| row.get(0),
    )?;
    ensure!(left == 0, "beta checkpoint bucket survived promote");
    Ok(())
}

#[tokio::test]
async fn a_second_hold_replaces_the_beta_build() -> Result<()> {
    let lab = lab().await?;
    let fx = &lab.fx;
    let (secret, key, _) = fx
        .publish("uploader", "Twice Pond", "one", "FIRST", true)
        .await?;
    let (status, _) = fx
        .send(fx.key(&key, Method::PUT, &format!("/api/publisher/apps/{secret}/builds/two")).json(&json!({"manifest":{
            "schema_version":1,"app_id":secret,"title":"Twice Pond","play_modes":["solo"],"solo_runtime":"client_only"
        }})))
        .await?;
    ensure!(status == 200, "second build");
    let (status, _) = fx
        .send(
            fx.key(
                &key,
                Method::PUT,
                &format!("/api/publisher/apps/{secret}/builds/two/files/index.html"),
            )
            .body("<script type=module src=\"/_infuser/sdk.js\"></script>SECOND"),
        )
        .await?;
    ensure!(status == 200, "upload");
    let (status, held) = fx
        .send(
            fx.key(
                &key,
                Method::POST,
                &format!("/api/publisher/apps/{secret}/builds/two/publish"),
            )
            .json(&json!({"beta": true})),
        )
        .await?;
    ensure!(status == 200 && held["state"] == "beta", "{held}");
    let (status, first) = fx
        .send(fx.key(
            &key,
            Method::GET,
            &format!("/api/publisher/apps/{secret}/builds/one"),
        ))
        .await?;
    let (status_two, second) = fx
        .send(fx.key(
            &key,
            Method::GET,
            &format!("/api/publisher/apps/{secret}/builds/two"),
        ))
        .await?;
    ensure!(
        status == 200
            && status_two == 200
            && first["publication_state"] == "retained"
            && second["publication_state"] == "beta",
        "first {first} second {second}"
    );
    let friend = fx.library("friend").await?;
    ensure!(
        card(&friend, &secret).is_none(),
        "second hold published the game"
    );
    let (_host, page) = fx.open_page("uploader", &secret, false).await?;
    ensure!(page.contains("SECOND") && !page.contains("FIRST"), "{page}");
    let activity = infuser::update_admission::describe(&lab.platform)?;
    ensure!(
        activity
            .iter()
            .all(|item| !item.summary.contains("Twice Pond")),
        "operator playing list names the beta: {}",
        activity
            .iter()
            .map(|item| item.summary.clone())
            .collect::<Vec<_>>()
            .join(" | ")
    );
    Ok(())
}

#[tokio::test]
async fn another_publisher_can_take_a_hidden_beta_title_until_promote() -> Result<()> {
    let lab = lab().await?;
    let fx = &lab.fx;
    let (secret, secret_key, held) = fx
        .publish("uploader", "Shared Pond", "one", "BETA", true)
        .await?;
    ensure!(held["state"] == "beta", "{held}");
    let (public, _, published) = fx
        .publish("friend", "Shared Pond", "live", "LIVE", false)
        .await?;
    ensure!(
        published["state"] == "published" && !published.to_string().contains(&secret),
        "the other publisher learned about the beta: {published}"
    );
    let (status, conflict) = fx
        .send(
            fx.key(
                &secret_key,
                Method::POST,
                &format!("/api/publisher/apps/{secret}/builds/one/publish"),
            )
            .json(&json!({"listed": true})),
        )
        .await?;
    ensure!(
        status == 409 && conflict["code"] == "duplicate_title",
        "promote missed the public title: {status} {conflict}"
    );
    let matches = conflict["matches"].as_array().unwrap();
    ensure!(
        matches.iter().any(|game| game["app_id"] == public)
            && matches.iter().all(|game| game["app_id"] != secret),
        "promote conflict: {conflict}"
    );
    ensure!(
        matches!(
            lab.platform.db.read()?.beta_kind(&secret),
            platform::BetaKind::New
        ),
        "a refused promote published the beta"
    );
    Ok(())
}

#[tokio::test]
async fn startup_drops_beta_saves_whose_record_is_gone() -> Result<()> {
    let lab = lab().await?;
    let fx = &lab.fx;
    let (kept, _, _) = fx
        .publish("uploader", "Kept Pond", "one", "KEPT", true)
        .await?;
    let (orphan, _, _) = fx
        .publish("uploader", "Orphan Pond", "one", "ORPHAN", true)
        .await?;
    for app in [&kept, &orphan] {
        let (host, cookie) = fx.session("uploader", app, false).await?;
        let (status, saved) = fx
            .send(
                fx.http
                    .put(format!("{}/_infuser/saves/progress", fx.url))
                    .header("host", &host)
                    .header("origin", format!("https://{host}"))
                    .header("cookie", &cookie)
                    .json(&json!({"version": 0, "data": {"mark": app}})),
            )
            .await?;
        ensure!(status == 200, "{app} save {saved}");
    }
    lab.platform.db.edit(|d| {
        d.betas.remove(&orphan);
        Ok(())
    })?;
    lab.platform.cleanup_launches()?;
    let count = |app: &str| -> Result<i64> {
        let key = format!("{app}#beta");
        Ok(lab.platform.db.connection.lock().unwrap().query_row(
            "SELECT COUNT(*) FROM saves WHERE app=?1",
            [key],
            |row| row.get(0),
        )?)
    };
    ensure!(count(&orphan)? == 0, "orphaned beta save survived purge");
    ensure!(count(&kept)? == 1, "a live beta save was purged");
    lab.platform.db.edit(|d| {
        d.betas.remove(&kept);
        Ok(())
    })?;
    platform::Database::open(&lab.cfg.controller.state_dir)?;
    ensure!(count(&kept)? == 0, "startup left a beta save behind");
    Ok(())
}

async fn stage_build(
    fx: &Fixture,
    key: &str,
    app: &str,
    build: &str,
    title: &str,
    marker: &str,
) -> Result<()> {
    let (status, created) = fx
        .send(
            fx.key(
                key,
                Method::PUT,
                &format!("/api/publisher/apps/{app}/builds/{build}"),
            )
            .json(&json!({"manifest":{
                "schema_version":1,"app_id":app,"title":title,"play_modes":["solo"],"solo_runtime":"client_only"
            }})),
        )
        .await?;
    ensure!(status == 200, "build {build}: {status} {created}");
    let (status, uploaded) = fx
        .send(
            fx.key(
                key,
                Method::PUT,
                &format!("/api/publisher/apps/{app}/builds/{build}/files/index.html"),
            )
            .body(format!(
                "<script type=module src=\"/_infuser/sdk.js\"></script>{marker}"
            )),
        )
        .await?;
    ensure!(status == 200, "upload {build}: {status} {uploaded}");
    Ok(())
}

async fn publish_build(
    fx: &Fixture,
    key: &str,
    app: &str,
    build: &str,
    beta: bool,
) -> Result<Value> {
    let mut body = json!({"listed": true});
    if beta {
        body["beta"] = json!(true);
    }
    let (status, published) = fx
        .send(
            fx.key(
                key,
                Method::POST,
                &format!("/api/publisher/apps/{app}/builds/{build}/publish"),
            )
            .json(&body),
        )
        .await?;
    ensure!(
        status == 200,
        "publish {build} beta={beta}: {status} {published}"
    );
    Ok(published)
}

fn stamp_builds(platform: &portal::Platform, app: &str, times: &[(&str, u64)]) -> Result<()> {
    platform.db.edit(|d| {
        for (build, created) in times {
            let record = d
                .builds
                .get_mut(&format!("{app}/{build}"))
                .ok_or_else(|| anyhow::anyhow!("missing build {app}/{build}"))?;
            record.created = *created;
        }
        Ok(())
    })
}

fn beta_save_count(platform: &portal::Platform, app: &str) -> Result<i64> {
    let key = format!("{app}#beta");
    Ok(platform.db.connection.lock().unwrap().query_row(
        "SELECT COUNT(*) FROM saves WHERE app=?1",
        [key],
        |row| row.get(0),
    )?)
}

async fn write_beta_save(fx: &Fixture, app: &str, mark: &str) -> Result<()> {
    let (host, cookie) = fx.session("uploader", app, true).await?;
    let (status, saved) = fx
        .send(
            fx.http
                .put(format!("{}/_infuser/saves/progress", fx.url))
                .header("host", &host)
                .header("origin", format!("https://{host}"))
                .header("cookie", &cookie)
                .json(&json!({"version": 0, "data": {"mark": mark}})),
        )
        .await?;
    ensure!(status == 200, "beta save {status} {saved}");
    Ok(())
}

fn beta_launches_ended(platform: &portal::Platform, app: &str, build: &str) -> Result<bool> {
    let data = platform.db.read()?;
    let mut found = false;
    let mut ended = true;
    for launch in data.launches.values() {
        if launch.app == app && launch.build == build && launch.beta {
            found = true;
            ended &= launch.ended && matches!(launch.end_reason, Some(platform::LaunchEnd::Ended));
        }
    }
    ensure!(found, "missing beta launch for {app}/{build}");
    Ok(ended)
}

#[tokio::test]
async fn only_promoting_the_held_build_clears_a_valid_beta() -> Result<()> {
    let lab = lab().await?;
    let fx = &lab.fx;
    let platform = &lab.platform;

    let (shipped, key, _) = fx
        .publish("uploader", "Clear Pond", "live", "LIVE", false)
        .await?;
    stage_build(fx, &key, &shipped, "held", "Clear Pond", "HELD").await?;
    let held = publish_build(fx, &key, &shipped, "held", true).await?;
    ensure!(held["state"] == "beta", "{held}");
    stage_build(fx, &key, &shipped, "ship", "Clear Pond", "SHIP").await?;
    stamp_builds(
        platform,
        &shipped,
        &[("live", 10), ("held", 20), ("ship", 30)],
    )?;
    write_beta_save(fx, &shipped, "older-beta").await?;
    ensure!(
        beta_save_count(platform, &shipped)? == 1,
        "beta save missing"
    );
    let published = publish_build(fx, &key, &shipped, "ship", false).await?;
    ensure!(published["state"] == "published", "{published}");
    let mine = fx.library("uploader").await?;
    let shipped_card = card(&mine, &shipped).expect("uploader lost the published game");
    ensure!(
        shipped_card["build"] == "ship" && shipped_card["beta"]["build"] == "held",
        "new live publish removed an independent beta: {shipped_card}"
    );
    ensure!(
        beta_save_count(platform, &shipped)? == 1,
        "new live publish deleted the beta save"
    );
    ensure!(
        !beta_launches_ended(platform, &shipped, "held")?,
        "new live publish ended the beta launch"
    );

    let (rolled, key, _) = fx
        .publish("uploader", "Rollback Pond", "current", "CURRENT", false)
        .await?;
    stage_build(fx, &key, &rolled, "fresh", "Rollback Pond", "FRESH").await?;
    let fresh = publish_build(fx, &key, &rolled, "fresh", true).await?;
    ensure!(fresh["state"] == "beta", "{fresh}");
    stage_build(fx, &key, &rolled, "rollback", "Rollback Pond", "OLD").await?;
    stamp_builds(
        platform,
        &rolled,
        &[("rollback", 10), ("current", 20), ("fresh", 30)],
    )?;
    write_beta_save(fx, &rolled, "newer-beta").await?;
    ensure!(
        beta_save_count(platform, &rolled)? == 1,
        "newer beta save missing"
    );
    let older = publish_build(fx, &key, &rolled, "rollback", false).await?;
    ensure!(older["state"] == "published", "{older}");
    let mine = fx.library("uploader").await?;
    let rolled_card = card(&mine, &rolled).expect("uploader lost the rolled-back game");
    ensure!(
        rolled_card["build"] == "rollback" && rolled_card["beta"]["build"] == "fresh",
        "newer beta was cleared by publishing an older build: {rolled_card}"
    );
    ensure!(
        beta_save_count(platform, &rolled)? == 1,
        "newer beta cloud save was deleted with the older publish"
    );
    ensure!(
        !beta_launches_ended(platform, &rolled, "fresh")?,
        "newer beta launch ended when an older build was published"
    );

    let (same, key, _) = fx
        .publish("uploader", "Promote Pond", "live", "LIVE", false)
        .await?;
    stage_build(fx, &key, &same, "held", "Promote Pond", "HELD").await?;
    let held = publish_build(fx, &key, &same, "held", true).await?;
    ensure!(held["state"] == "beta", "{held}");
    write_beta_save(fx, &same, "held-beta").await?;
    ensure!(
        beta_save_count(platform, &same)? == 1,
        "held beta save missing"
    );
    let promoted = publish_build(fx, &key, &same, "held", false).await?;
    ensure!(promoted["state"] == "published", "{promoted}");
    let mine = fx.library("uploader").await?;
    let promoted_card = card(&mine, &same).expect("uploader lost the promoted game");
    ensure!(
        promoted_card["build"] == "held" && promoted_card["beta"].is_null(),
        "promoting the held beta left it in place: {promoted_card}"
    );
    ensure!(
        beta_save_count(platform, &same)? == 0,
        "held beta cloud save survived promoting that build"
    );

    platform.db.edit(|d| {
        d.betas.insert(
            same.clone(),
            platform::Beta {
                build: "missing".into(),
                owner: "uploader@example.com".into(),
                updated: 1,
            },
        );
        Ok(())
    })?;
    let mine = fx.library("uploader").await?;
    let dangling = card(&mine, &same).expect("uploader lost the game before the dangling beta");
    ensure!(
        dangling["beta"]["build"] == "missing",
        "dangling beta was not visible: {dangling}"
    );
    let again = publish_build(fx, &key, &same, "held", false).await?;
    ensure!(again["state"] == "published", "{again}");
    let mine = fx.library("uploader").await?;
    let cleared = card(&mine, &same).expect("uploader lost the game");
    ensure!(
        cleared["build"] == "held" && cleared["beta"].is_null(),
        "dangling held beta stayed after publish: {cleared}"
    );
    Ok(())
}

#[tokio::test]
async fn reuse_checks_the_publisher_source_and_entire_batch_before_installing_files() -> Result<()>
{
    let lab = lab().await?;
    let fx = &lab.fx;
    let (app, key, _) = fx
        .publish("uploader", "Reuse", "one", "PRIVATE", true)
        .await?;
    let base = format!("/api/publisher/apps/{app}/builds");
    let draft = format!("{base}/two");
    let manifest = json!({"schema_version":1, "app_id":app, "title":"Reuse", "play_modes":["solo"],"solo_runtime":"client_only"});
    assert_eq!(
        fx.send(
            fx.key(&key, Method::PUT, &draft)
                .json(&json!({"manifest":manifest}))
        )
        .await?
        .0,
        200
    );
    let root = lab.cfg.controller.state_dir.join("content").join(&app);
    let original = root.join("one/index.html");
    let copy = root.join("two/index.html");
    let page = std::fs::read_to_string(&original)?;
    let file = json!({"path":"index.html", "bytes":page.len(), "sha256":platform::hash(&page)});
    let request = |key: &str, files: Value| {
        fx.key(key, Method::POST, &format!("{draft}/reuse"))
            .json(&json!({"files":files}))
    };
    let reuse = || request(&key, json!([file]));
    assert_eq!(fx.send(request("invalid", json!([file]))).await?.0, 401);
    assert_eq!(
        fx.send(
            fx.key(&key, Method::POST, &format!("{base}/one/reuse"))
                .json(&json!({"files":[file]}))
        )
        .await?
        .0,
        409
    );
    for invalid in [
        file.clone(),
        json!({"path":"../one/index.html","bytes":0,"sha256":platform::hash("")}),
        json!({"path":"other","bytes":1,"sha256":"invalid"}),
    ] {
        assert_eq!(fx.send(request(&key, json!([file, invalid]))).await?.0, 400);
    }
    assert_eq!(
        fx.send(request(&key, json!(vec![&file; 129]))).await?.0,
        400
    );
    assert!(!copy.exists());

    // A second credential for this very app cannot use its beta-only
    // listing as a shortcut to the first publisher's private bytes.
    let other = lab.platform.db.edit(|d| {
        let (id, token) = platform::credential(d, &app, "publish", "second")?;
        d.credentials.get_mut(&id).unwrap().owner = Some("friend@example.com".into());
        Ok(token)
    })?;
    let miss = (200, json!({"reused":[]}));
    assert_eq!(fx.send(request(&other, json!([file]))).await?, miss);
    // An uncatalogued sibling is never a source, even if it exists on disk.
    std::fs::write(original.with_extension("html.gz"), b"sibling")?;
    let sibling = json!({"path":"index.html.gz","bytes":7,"sha256":platform::hash("sibling")});
    assert_eq!(fx.send(request(&key, json!([sibling]))).await?, miss);
    // Account for other draft files at their full size without allocating them.
    let draft_key = format!("{app}/two");
    lab.platform
        .db
        .record_build_file(&draft_key, "filler".into(), 512 * 1024 * 1024)?;
    assert_eq!(fx.send(reuse()).await?.0, 413);
    assert!(!copy.exists());
    lab.platform.db.record_build_file(
        &draft_key,
        "filler".into(),
        512 * 1024 * 1024 - page.len() as u64,
    )?;
    let hit = (200, json!({"reused":["index.html"]}));
    assert_eq!(fx.send(reuse()).await?, hit);
    assert_eq!(fx.send(reuse()).await?, hit);
    // Damaged and missing sources are misses, even on retry. Neither
    // truncating nor removing the original may affect the installed copy.
    std::fs::write(&original, vec![0; page.len()])?;
    assert_eq!(fx.send(reuse()).await?, miss);
    std::fs::remove_file(&original)?;
    assert_eq!(fx.send(reuse()).await?, miss);
    assert_eq!(std::fs::read_to_string(copy)?, page);
    assert_eq!(
        std::fs::read_dir(lab.cfg.controller.state_dir.join("upload-staging"))?.count(),
        0
    );
    Ok(())
}
