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
        let (status, created) = self
            .send(self.key(&key, Method::PUT, &base).json(&json!({"manifest":{
                "schema_version":1,"app_id":app,"title":title,"play_modes":["solo"],"solo_runtime":"client_only"
            }})))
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
}

fn card<'a>(library: &'a Value, id: &str) -> Option<&'a Value> {
    library["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|app| app["id"] == id)
}

#[tokio::test]
async fn unpublished_beta_stays_private_until_promoted_or_discarded() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (auth, _auth) = serve(Router::new().route(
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
    let (url, _server) = serve(portal::router(p.clone())).await?;
    let fx = Fixture {
        url,
        http: Client::new(),
    };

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
    let admin_card = card(&admin, &secret).expect("admin hidden shelf");
    ensure!(
        admin_card["preview"] == true && admin_card["beta"].is_null(),
        "admin view of a new beta should stay the normal hidden-game shelf: {admin_card}"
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
