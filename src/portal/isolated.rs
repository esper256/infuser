//! One private session control pipe per running executable. No general HTTP forwarding.
use super::*;
use crate::{config::NetworkPolicy, docker::Docker, store::Instance};
use anyhow::Context;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    task::JoinHandle,
    time::{Duration, timeout},
};

pub(super) fn routes() -> Router<Platform> {
    Router::new()
        .route(
            "/api/server/v1/register",
            post(dedicated::register).layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/api/server/v1/sessions",
            put(dedicated::report).layer(DefaultBodyLimit::max(131072)),
        )
        .route(
            "/api/server/v1/connections/{connection}/admission",
            post(dedicated::admission).layer(DefaultBodyLimit::max(8192)),
        )
        .route(
            "/api/server/v1/connections/{connection}/result",
            put(dedicated::result).layer(DefaultBodyLimit::max(8192)),
        )
        .route("/api/server/v1/control", get(dedicated::control))
}

#[derive(Default)]
pub struct SessionLinks(BTreeMap<String, JoinHandle<()>>);
impl SessionLinks {
    pub fn sync(&mut self, p: &Platform) {
        let state = p.controller.snapshot();
        let active = state
            .games
            .iter()
            .filter(|(_, i)| i.reserved() && i.spec.network == NetworkPolicy::Isolated)
            .map(|(id, i)| (i.attempt.clone(), (id, i)))
            .collect::<BTreeMap<_, _>>();
        self.0.retain(|attempt, task| {
            if !active.contains_key(attempt) {
                task.abort();
                return false;
            }
            !task.is_finished()
        });
        for (attempt, (id, i)) in active {
            self.0.entry(attempt).or_insert_with(|| {
                let (p, id, i, owner) = (p.clone(), id.clone(), i.clone(), state.owner.clone());
                tokio::spawn(async move {
                    // The nonblocking controller starts Docker concurrently. Do not
                    // wait a whole controller tick (up to 30 s) if attach races start.
                    let mut delay = Duration::from_millis(200);
                    loop {
                        let _ = serve(&p, &id, &i, &owner).await;
                        tracing::debug!(app_id=%id, "executable session pipe closed");
                        tokio::time::sleep(delay).await;
                        delay = (delay * 2).min(Duration::from_secs(2));
                    }
                })
            });
        }
    }
}
impl Drop for SessionLinks {
    fn drop(&mut self) {
        for task in self.0.values() {
            task.abort();
        }
    }
}

async fn serve(p: &Platform, id: &str, i: &Instance, owner: &str) -> Result<()> {
    let settings = &p.config().controller;
    let token = crate::connections::instance_token(&settings.state_dir, owner, id, &i.attempt)?;
    let mut child = Docker {
        settings: settings.clone(),
    }
    .pipe(id, i, owner, "api")
    .await?;
    let input = child.stdout.as_mut().context("missing stdout")?;
    let output = child.stdin.as_mut().context("missing stdin")?;
    let router = with_deployment_gates(routes(), p.clone());
    loop {
        // The container may send arbitrary bytes. Bound memory and per-instance work.
        let len = input.read_u32().await? as usize;
        anyhow::ensure!(len <= 131072 + 8192);
        let mut frame = vec![0; len];
        timeout(Duration::from_secs(3), input.read_exact(&mut frame)).await??;
        let response = dispatch(p, &router, &i.attempt, &token, &frame)
            .await
            .unwrap_or_else(|_| StatusCode::BAD_REQUEST.into_response());
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), 250000).await?;
        let headers = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        timeout(Duration::from_secs(3), async {
            output
                .write_u32((headers.len() + body.len()) as u32)
                .await?;
            output.write_all(headers.as_bytes()).await?;
            output.write_all(&body).await
        })
        .await??;
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn dispatch(
    p: &Platform,
    router: &Router,
    attempt: &str,
    token: &str,
    frame: &[u8],
) -> Result<Response> {
    use subtle::ConstantTimeEq;
    let mut fields = frame.splitn(4, |b| *b == b'\n');
    let method = fields.next().context("method")?;
    let path = fields.next().context("path")?;
    let auth = fields.next().context("authorization")?;
    let body = fields.next().context("body")?;
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, p.domain())
        .header(header::AUTHORIZATION, auth)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_vec()))?;
    let valid = bearer(request.headers()).is_some_and(|value| {
        if request.uri().path() == "/api/server/v1/register" {
            bool::from(value.as_bytes().ct_eq(token.as_bytes()))
        } else {
            p.connection_signer
                .access_scope(value, now())
                .is_ok_and(|s| s.instance_id == attempt)
        }
    });
    if !valid {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    }
    Ok(router.clone().oneshot(request).await?)
}

#[tokio::test]
async fn private_routes_obey_deployment_holds_and_bind_tokens_to_the_pipe() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let config: Config = toml::from_str(&format!("[controller]\nstate_dir={:?}", tmp.path()))?;
    let engine = Arc::new(Docker {
        settings: config.controller.clone(),
    });
    let p = Platform::open(Arc::new(Controller::open(config, engine)?))?;
    let router = with_deployment_gates(routes(), p.clone());
    let gate = &p.controller.maintenance;
    let hold = gate.begin("backup", || Ok(true))?.unwrap();
    let registration = b"POST\n/api/server/v1/register\nBearer first\n{}";
    assert_eq!(
        dispatch(&p, &router, "one", "first", registration)
            .await?
            .status(),
        503
    );
    assert_eq!(
        dispatch(&p, &router, "two", "second", registration)
            .await?
            .status(),
        401
    );
    gate.end(&hold.id);
    assert_eq!(
        dispatch(&p, &router, "one", "first", registration)
            .await?
            .status(),
        422
    );
    let token = p.connection_signer.access_token(&crate::dedicated::Scope {
        app_id: "pond".into(),
        deployment_id: None,
        group_id: "home".into(),
        instance_id: "one".into(),
        build_id: "first".into(),
        exp: now() + 60,
    })?;
    let path = format!("GET\n/api/publisher/capabilities\nBearer {token}\n");
    assert_eq!(
        dispatch(&p, &router, "two", "second", path.as_bytes())
            .await?
            .status(),
        401
    );
    assert_eq!(
        dispatch(&p, &router, "one", "first", path.as_bytes())
            .await?
            .status(),
        404
    );
    Ok(())
}
