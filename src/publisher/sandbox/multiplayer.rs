use super::*;
use crate::{docker::Engine, turn};

pub(super) async fn platform(
    mut cfg: Config,
    project: &Path,
    settings: &Value,
    manifest: &Manifest,
    args: &[String],
    host: &str,
    mut spec: Option<crate::config::Game>,
) -> Result<(Platform, impl Sized + use<>)> {
    let state = cfg.controller.state_dir.clone();
    let peer = manifest
        .multiplayer
        .as_ref()
        .filter(|m| m.mode == Mode::PeerHosted);
    let managed = matches!(manifest.solo_runtime, Some(SoloRuntime::SharedServer))
        || manifest
            .multiplayer
            .as_ref()
            .is_some_and(|m| matches!(m.mode, Mode::Dedicated | Mode::PersistentWorld));
    let mut turn_port = 0;
    let secret_file = state.join("turn.secret");
    if let Some(m) = peer {
        if m.adapter.is_some() {
            let port = option(args, "--peerjs-port")
                .context("Start a local PeerServer and pass --peerjs-port PORT")?
                .parse::<u16>()?;
            tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .context("Start the loopback PeerServer first")?;
            cfg.controller.peerjs_port = Some(port);
        }
        turn_port = TcpListener::bind("127.0.0.1:0").await?.local_addr()?.port();
        fs::write(&secret_file, secret())?;
        cfg.controller.turn = Some(crate::config::Turn {
            engine: crate::config::TurnEngine::Embedded,
            listen_ip: Some([127, 0, 0, 1].into()),
            public_ip: Some([127, 0, 0, 1].into()),
            socket: None,
            secret_file: secret_file.clone(),
            urls: vec![
                format!("turn:127.0.0.1:{turn_port}?transport=udp"),
                format!("turn:127.0.0.1:{turn_port}?transport=tcp"),
            ],
            relay_port_start: 18800,
            relay_port_end: 18899,
        });
    }
    for name in ["River", "Sky"] {
        platform::member(
            &cfg,
            &format!("{}@example.com", name.to_lowercase()),
            name,
            true,
            true,
        )?;
    }
    let isolated = spec.is_some();
    let engine: Arc<dyn Engine> = if isolated {
        Arc::new(crate::docker::Docker {
            settings: cfg.controller.clone(),
        })
    } else if managed {
        let server = &settings["server"];
        let health_path = server["health_path"].as_str().unwrap_or("/healthz");
        ensure!(
            health_path.starts_with('/'),
            "server.health_path must start with /"
        );
        let (entry, port) = if let Some(port) = option(args, "--server-port") {
            ensure!(
                !has(args, "--node-server") && !manifest.dedicated_sessions(),
                "Use --node-server alone for managed sessions. --server-port is for the legacy transport."
            );
            let port = port.parse::<u16>()?;
            tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .context("Start your local game server first")?;
            (None, port)
        } else {
            ensure!(
                has(args, "--node-server"),
                "This game needs its backend. Use --node-server for the trusted Node entry or --server-port PORT for a running legacy server."
            );
            ensure!(
                server["runtime"] == "node",
                "Declare a local Node server with server.dir and server.entry"
            );
            let source = project
                .join(server["dir"].as_str().context("Missing server.dir")?)
                .canonicalize()?;
            let entry = source
                .join(server["entry"].as_str().context("Missing server.entry")?)
                .canonicalize()
                .context("Cannot find server.entry")?;
            ensure!(
                source.starts_with(project) && entry.starts_with(&source) && entry.is_file(),
                "Server must be inside the project"
            );
            let port = TcpListener::bind("127.0.0.1:0").await?.local_addr()?.port();
            (Some(entry), port)
        };
        spec = Some(serde_json::from_value(
            json!({"image":format!("sha256:{}","a".repeat(64)),"container_port":port,"web":true,"memory_mb":128,"cpu_millis":250,"idle_seconds":5}),
        )?);
        Arc::new(local_node::Runtime {
            entry,
            health_path: health_path.into(),
            node: "node".into(),
            state: state.clone(),
            api: format!("http://{host}"),
            port,
            child: Default::default(),
        })
    } else {
        cfg.controller.docker_socket = state.join("unused.sock");
        Arc::new(crate::docker::Docker {
            settings: cfg.controller.clone(),
        })
    };
    let c = Arc::new(Controller::open(cfg, engine)?);
    let p = Platform::open(c.clone())?;
    if let Some(spec) = spec {
        c.register(APP, spec)?;
        if !isolated {
            let controller = c.clone();
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(std::time::Duration::from_millis(200));
                loop {
                    tick.tick().await;
                    if let Err(err) = controller.reconcile(now()).await {
                        eprintln!("Local server: {err}");
                    }
                }
            });
        }
    }
    let relay = if let Some(config) = &p.controller.config.controller.turn {
        p.listen_turn_bridge()?;
        Some(
            turn::start(turn::Params {
                secret: fs::read(secret_file)?,
                realm: DOMAIN.into(),
                listen_ip: std::net::Ipv4Addr::LOCALHOST,
                listen_port: turn_port,
                public_ip: std::net::Ipv4Addr::LOCALHOST,
                relay_start: config.relay_port_start,
                relay_end: config.relay_port_end,
                udp: true,
                tcp: true,
                admit: turn::Admission::new(),
                metrics_path: None,
                socket: Some(state.join("turn.sock")),
            })
            .await?,
        )
    } else {
        None
    };
    Ok((p, relay))
}

// Mirror the older Caddy /_infuser/server/ path for games that implement their
// own transport. The platform checks the lease and supplies the only upstream.
pub(super) async fn proxy(lab: &Lab, mut req: Request) -> Result<Response> {
    use hyper_util::rt::TokioIo;
    let checked = portal::proxy_auth(State(lab.platform.clone()), req.headers().clone())
        .await
        .into_response();
    if !checked.status().is_success() {
        return Ok(checked);
    }
    let addr: std::net::SocketAddr = checked.headers()["x-infuser-upstream"].to_str()?.parse()?;
    ensure!(addr.ip().is_loopback(), "Expected a local server");
    let stream = tokio::net::TcpStream::connect(addr).await?;
    let (mut sender, connection) =
        hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(connection.with_upgrades());
    for name in [
        "cookie",
        "authorization",
        "x-infuser-port",
        "x-infuser-upstream",
    ] {
        req.headers_mut().remove(name);
    }
    *req.uri_mut() = req
        .uri()
        .path_and_query()
        .unwrap()
        .as_str()
        .strip_prefix("/_infuser/server")
        .unwrap()
        .parse()?;
    let downstream = hyper::upgrade::on(&mut req);
    let mut response = sender.send_request(req).await?;
    response.headers_mut().remove(header::SET_COOKIE);
    if response.status() == StatusCode::SWITCHING_PROTOCOLS {
        let upstream = hyper::upgrade::on(&mut response);
        tokio::spawn(async move {
            if let Ok((client, backend)) = tokio::try_join!(downstream, upstream) {
                let _ = tokio::io::copy_bidirectional(
                    &mut TokioIo::new(client),
                    &mut TokioIo::new(backend),
                )
                .await;
            }
        });
    }
    Ok(response.map(Body::new))
}
