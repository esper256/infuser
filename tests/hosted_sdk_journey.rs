use anyhow::{Result, ensure};
use axum::{
    Router,
    http::{HeaderMap, StatusCode},
    routing::get,
};
use infuser::{config::Config, controller::Controller, docker::Docker, platform, portal};
use serde_json::{Value, json};
use std::{
    fs,
    sync::Arc,
    time::{Duration, SystemTime},
};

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
            axum::serve(listener, router).await.unwrap()
        })),
    ))
}

fn script(path: &str) -> String {
    format!(r#"<script type="module" src="{path}"></script>"#)
}

#[tokio::test]
async fn hosted_index_is_injected_without_a_stale_validator() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let auth = Router::new().route(
        "/oauth2/auth",
        get(|headers: HeaderMap| async move {
            let email = if headers.get("cookie").and_then(|value| value.to_str().ok())
                == Some("member=admin")
            {
                "admin@example.com"
            } else {
                ""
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
                    ("Set-Cookie", ""),
                ],
            )
        }),
    );
    let (auth_url, _auth) = serve(auth).await?;
    let state = dir.path().join("state");
    let cfg: Config = toml::from_str(&format!(
        "[controller]\nstate_dir={:?}\nauth_url={:?}\ndisk_reserve_mb=64",
        state.display().to_string(),
        format!("{auth_url}/oauth2/auth")
    ))?;
    platform::member(&cfg, "admin@example.com", "Admin", true, true)?;
    let platform = portal::Platform::open(Arc::new(Controller::open(
        cfg.clone(),
        Arc::new(Docker {
            settings: cfg.controller.clone(),
        }),
    )?))?;
    let (url, _server) = serve(portal::router(platform)).await?;
    let http = reqwest::Client::new();
    let admin = |method: reqwest::Method, path: &str| {
        http.request(method, format!("{url}{path}"))
            .header("host", "games.example.com")
            .header("cookie", "member=admin")
            .header("origin", "https://games.example.com")
    };
    let connection: Value = admin(reqwest::Method::POST, "/api/admin/credentials")
        .json(&json!({"app":"lantern","label":"Publisher"}))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let token = connection["token"].as_str().unwrap();
    let publisher = |method: reqwest::Method, path: &str| {
        http.request(method, format!("{url}{path}"))
            .header("host", "games.example.com")
            .bearer_auth(token)
    };
    let versioned = json!({
        "schema_version": 1, "app_id": "lantern", "title": "Lantern",
        "play_modes": ["solo"], "solo_runtime": "client_only",
        "sdk": {"major": 1, "api_major": 1, "required_capabilities": ["identity.v1"]}
    });
    let legacy = json!({
        "schema_version": 1, "app_id": "lantern", "title": "Lantern",
        "play_modes": ["solo"], "solo_runtime": "client_only"
    });

    async fn publish(
        publisher: &impl Fn(reqwest::Method, &str) -> reqwest::RequestBuilder,
        build: &str,
        manifest: &Value,
        html: &str,
        spa: bool,
    ) -> Result<()> {
        publisher(reqwest::Method::PUT, &format!("/api/publisher/apps/lantern/builds/{build}"))
            .json(&json!({"manifest": manifest, "server": null, "spa": spa, "cross_origin_isolation": true}))
            .send()
            .await?
            .error_for_status()?;
        publisher(
            reqwest::Method::PUT,
            &format!("/api/publisher/apps/lantern/builds/{build}/files/index.html"),
        )
        .body(html.to_owned())
        .send()
        .await?
        .error_for_status()?;
        publisher(
            reqwest::Method::POST,
            &format!("/api/publisher/apps/lantern/builds/{build}/publish"),
        )
        .json(&json!({"listed": true}))
        .send()
        .await?
        .error_for_status()?;
        Ok(())
    }
    async fn open(
        admin: &impl Fn(reqwest::Method, &str) -> reqwest::RequestBuilder,
        http: &reqwest::Client,
        url: &str,
    ) -> Result<(String, String)> {
        let launch: Value = admin(reqwest::Method::POST, "/api/apps/lantern/launch")
            .json(&json!({}))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let link = reqwest::Url::parse(launch["url"].as_str().unwrap())?;
        let host = link.host_str().unwrap().to_string();
        let ticket = link
            .fragment()
            .unwrap()
            .strip_prefix("infuser=")
            .unwrap()
            .to_string();
        http.post(format!("{url}/_infuser/session"))
            .header("host", &host)
            .header("origin", format!("https://{host}"))
            .json(&json!({"token": ticket}))
            .send()
            .await?
            .error_for_status()?;
        Ok((host, ticket))
    }

    let head = "<head><title>Lantern</title></head><p>Play</p>";
    publish(&publisher, "with-head", &versioned, head, true).await?;
    let page_path = state.join("content/lantern/with-head/index.html");
    fs::File::options()
        .write(true)
        .open(&page_path)?
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000))?;
    fs::write(
        state.join("content/lantern/with-head/index.html.br"),
        b"not-html",
    )?;
    let (host, ticket) = open(&admin, &http, &url).await?;
    let game = |method: reqwest::Method, path: &str| {
        http.request(method, format!("{url}{path}"))
            .header("host", &host)
            .bearer_auth(&ticket)
            .header("origin", format!("https://{host}"))
    };
    let played = game(reqwest::Method::GET, "/")
        .header("accept-encoding", "br, gzip")
        .send()
        .await?;
    assert_eq!(played.status(), 200);
    assert!(played.headers().get("content-encoding").is_none());
    assert!(played.headers().get("last-modified").is_none());
    assert_eq!(played.headers()["content-type"], "text/html");
    assert_eq!(played.headers()["cache-control"], "private, no-cache");
    assert_eq!(
        played.headers()["cross-origin-embedder-policy"],
        "require-corp"
    );
    let etag = played.headers()["etag"].to_str()?.to_string();
    let body = played.text().await?;
    let injected = script("/_infuser/sdk/v1.js");
    assert_eq!(
        body,
        format!("<head>{injected}<title>Lantern</title></head><p>Play</p>")
    );
    assert_eq!(fs::read_to_string(&page_path)?, head);

    let fallback = game(reqwest::Method::GET, "/room")
        .header("accept", "text/html")
        .send()
        .await?
        .text()
        .await?;
    assert_eq!(fallback, body);

    let stale_mtime = game(reqwest::Method::GET, "/index.html")
        .header("if-modified-since", "Sun, 09 Sep 2001 01:46:40 GMT")
        .send()
        .await?;
    assert_eq!(stale_mtime.status(), 200);
    assert_eq!(stale_mtime.text().await?, body);
    let future = game(reqwest::Method::GET, "/")
        .header("if-modified-since", "Wed, 01 Jan 2099 00:00:00 GMT")
        .header("if-none-match", "\"0-1000000000\"")
        .send()
        .await?;
    assert_eq!(future.status(), 200);
    assert_eq!(future.text().await?, body);
    let fresh = game(reqwest::Method::GET, "/")
        .header("if-none-match", &etag)
        .send()
        .await?;
    assert_eq!(fresh.status(), 304);
    assert_eq!(fresh.headers()["etag"], etag);
    assert!(fresh.headers().get("last-modified").is_none());
    assert!(fresh.text().await?.is_empty());
    let head_req = game(reqwest::Method::HEAD, "/").send().await?;
    assert_eq!(head_req.status(), 200);
    assert_eq!(head_req.headers()["etag"], etag);
    assert_eq!(head_req.headers()["content-length"], body.len().to_string());
    assert!(head_req.text().await?.is_empty());

    let bare = "<script src=\"/_infuser/sdk.js\"></script><p>Play</p>";
    publish(&publisher, "no-head", &versioned, bare, false).await?;
    let (host, ticket) = open(&admin, &http, &url).await?;
    let played = http
        .get(format!("{url}/"))
        .header("host", &host)
        .bearer_auth(&ticket)
        .header("origin", format!("https://{host}"))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    assert_eq!(
        played,
        format!("{injected}<script src=\"/_infuser/sdk.js\"></script><p>Play</p>")
    );

    let tagged = "<head><script src=\"/_infuser/sdk.js\"></script><p>Old</p></head>";
    publish(&publisher, "tagged", &legacy, tagged, false).await?;
    let (host, ticket) = open(&admin, &http, &url).await?;
    let played = http
        .get(format!("{url}/"))
        .header("host", &host)
        .bearer_auth(&ticket)
        .header("origin", format!("https://{host}"))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    assert_eq!(played, tagged);
    ensure!(!played.contains("/_infuser/sdk/v1.js"));
    Ok(())
}
