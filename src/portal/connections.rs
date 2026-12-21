//! Verified WebSocket admission and transport for managed dedicated sessions.
use super::*;
use crate::connections::{Attempt, Identity, PROOF_SECONDS, State as ConnectionState};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use futures_util::{SinkExt, StreamExt};
use tokio::time::{Duration, Instant, timeout};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message as Upstream, client::IntoClientRequest},
};

trait BackendIo: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> BackendIo for T {}
type Backend = WebSocketStream<Box<dyn BackendIo>>;
// Bound the number of host-side Docker CLI processes, including pending upgrades.
static GAMEPLAY_PIPES: tokio::sync::Semaphore =
    tokio::sync::Semaphore::const_new(crate::connections::MAX_ISOLATED_CONNECTIONS);

fn capacity_error() -> anyhow::Error {
    crate::dedicated::fault(
        429,
        "capacity_unavailable",
        "Game connections are full. Try again shortly.",
    )
}

fn gameplay_pipe() -> Result<tokio::sync::SemaphorePermit<'static>> {
    GAMEPLAY_PIPES.try_acquire().map_err(|_| capacity_error())
}

#[test]
fn isolated_connection_limit_includes_pending_upgrades() {
    let limit = crate::dedicated::capabilities()["max_isolated_connections"]
        .as_u64()
        .unwrap();
    assert_eq!(limit, 32);
    let mut permits: Vec<_> = (0..limit).map(|_| gameplay_pipe().unwrap()).collect();
    let error = gameplay_pipe()
        .unwrap_err()
        .downcast::<crate::dedicated::Fault>()
        .unwrap();
    assert_eq!((error.status, error.code), (429, "capacity_unavailable"));
    permits.pop();
    assert!(gameplay_pipe().is_ok());
}

fn prune(p: &Platform) -> Result<()> {
    let time = now();
    let authorized =
        p.db.read()?
            .launches
            .into_iter()
            .filter(|(_, l)| l.authorized(time))
            .map(|(id, _)| id)
            .collect();
    p.connections.lock().unwrap().prune(time, &authorized);
    Ok(())
}

pub(super) async fn resumable(State(p): State<Platform>, h: HeaderMap) -> Answer {
    let _guard = p.publishing.lock().unwrap();
    let (id, l) = allowed(&p, &h)?;
    if l.guest || !p.db.catalog()?.launch_build(&id, &l)?.manifest.recovery() {
        return Ok(reply(json!([])));
    }
    let mut response = reply(recovery::list(&p, &id, &l)?);
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("private, no-store"),
    );
    Ok(response)
}

pub(super) async fn options(State(p): State<Platform>, h: HeaderMap) -> Answer {
    let (launch_id, launch) = allowed(&p, &h)?;
    let data = p.db.catalog()?;
    let build = data.launch_build(&launch_id, &launch)?;
    Ok(reply(
        json!({"epoch":p.connection_epoch,"connection":build.manifest.server_connection.clone().unwrap_or_default(),"limits":crate::dedicated::capabilities()}),
    ))
}

fn allowed(p: &Platform, h: &HeaderMap) -> Result<(String, Launch)> {
    let (id, launch) = p.game(h)?;
    let data = p.db.read()?;
    let build = data.launch_build(&id, &launch)?;
    ensure!(
        build.server.as_ref().is_some_and(|server| server.web)
            && build.manifest.dedicated_sessions(),
        fault(
            422,
            "this build does not declare managed WebSocket connections"
        )
    );
    Ok((id, launch))
}

fn owned(p: &Platform, h: &HeaderMap, id: &str) -> Result<(Launch, Attempt)> {
    let (launch_id, launch) = allowed(p, h)?;
    prune(p)?;
    let attempts = p.connections.lock().unwrap();
    let attempt = attempts
        .0
        .get(id)
        .filter(|a| a.identity.launch_id == launch_id)
        .ok_or_else(|| fault(404, "unknown connection attempt"))?;
    Ok((launch, attempt.clone()))
}

// Call with publishing held, so release/promotion cannot change the lease while
// we validate and renew it. Authentication is rechecked, not cached from upgrade.
fn validate(p: &Platform, h: &HeaderMap, attempt: &Attempt) -> Result<()> {
    let (id, launch) = allowed(p, h)?;
    let claiming = attempt.identity.seat_id.is_some()
        && attempt.identity.request.action == crate::dedicated::Action::Resume
        && attempt.state != ConnectionState::Connected
        && launch.lease_id.as_ref() != Some(&attempt.lease_id);
    ensure!(
        id == attempt.identity.launch_id
            && (claiming || launch.lease_id.as_deref() == Some(attempt.lease_id.as_str())),
        fault(410, "connection lease ended")
    );
    let data = p.db.read()?;
    ensure!(
        launch.app == attempt.identity.app_id
            && launch.runtime_id() == attempt.identity.runtime_id()
            && launch.build == attempt.identity.build_id
            && data.deployment_group(launch.runtime_id()) == attempt.identity.group_id
            && data
                .deployed(launch.runtime_id())
                .is_some_and(|a| a.build == launch.build),
        fault(409, "connection build changed")
    );
    let state = p.controller.snapshot();
    let instance = state
        .games
        .get(launch.runtime_id())
        .ok_or_else(|| fault(410, "server ended"))?;
    ensure!(
        instance.attempt == attempt.identity.instance_id
            && instance.phase == crate::store::Phase::Ready,
        fault(410, "server instance ended")
    );
    if claiming {
        return recovery::validate(p, attempt, &launch);
    }
    p.controller.lease(
        launch.runtime_id(),
        &attempt.lease_id,
        launch
            .lease_token
            .as_deref()
            .ok_or_else(|| fault(410, "lease ended"))?,
        "get",
        now(),
    )?;
    Ok(())
}

fn view(attempt: &Attempt) -> Value {
    json!({"lease_id":attempt.lease_id,"attempt_id":attempt.identity.connection_id,"state":attempt.state,
        "error":attempt.error.as_ref().map(|code| json!({"code":code})),"expires_at":attempt.identity.exp,
        "session":attempt.session.as_ref().map(|s|json!({"id":s.id,"label":s.label,"activity":s.activity,"max_players":s.max_players})),
        "admitted":attempt.admission.as_deref() == Some("accepted")})
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum Prepare {
    Intent(crate::dedicated::Request),
    Recover { claim: String },
}

pub(super) async fn prepare(
    State(p): State<Platform>,
    Path(id): Path<String>,
    h: HeaderMap,
    Json(body): Json<Prepare>,
) -> Answer {
    p.origin(&h, host(&h))?;
    ensure!(
        id.len() == 48
            && id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        fault(
            400,
            "attempt ID must be epoch plus 32 lowercase hex characters"
        )
    );
    ensure!(
        id.starts_with(&p.connection_epoch),
        fault(
            409,
            "connection coordinator restarted; request a new attempt"
        )
    );
    let _guard = p.publishing.lock().unwrap();
    let (launch_id, launch) = allowed(&p, &h)?;
    {
        prune(&p)?;
        let attempts = p.connections.lock().unwrap();
        if let Some(existing) = attempts.0.get(&id) {
            ensure!(
                existing.identity.launch_id == launch_id,
                fault(404, "unknown connection attempt")
            );
            ensure!(
                match &body {
                    Prepare::Intent(request) =>
                        existing.claim_hash.is_none() && &existing.identity.request == request,
                    Prepare::Recover { claim } =>
                        existing.claim_hash.as_ref() == Some(&hash(claim)),
                },
                crate::dedicated::fault(
                    409,
                    "attempt_conflict",
                    "A retry must keep the same admission request."
                )
            );
            return Ok(reply(view(existing)));
        }
    }
    use crate::dedicated::{Action, Request, Target};
    let recoverable = !launch.guest
        && p.db
            .catalog()?
            .launch_build(&launch_id, &launch)?
            .manifest
            .recovery();
    if recoverable {
        ensure!(
            !p.connections
                .lock()
                .unwrap()
                .0
                .values()
                .any(|a| a.identity.launch_id == launch_id && !a.state.terminal()),
            crate::dedicated::fault(409, "already_connected", "Leave your current match first.")
        );
    }
    let mut exp = now() + PROOF_SECONDS;
    let mut lease_id = launch.lease_id.clone();
    let mut seat_id = None;
    let mut claim_hash = None;
    let body = match body {
        Prepare::Intent(body) => {
            if recoverable {
                ensure!(
                    body.action != Action::Resume,
                    crate::dedicated::fault(
                        409,
                        "resume_expired",
                        "Choose a resumable match first."
                    )
                );
                seat_id = Some(secret()[..32].into());
            }
            body
        }
        Prepare::Recover { claim } => {
            ensure!(
                recoverable,
                fault(422, "this launch does not support recovery")
            );
            ensure!(
                matches!(
                    p.runtime_view(&launch, false)?["state"].as_str(),
                    Some("idle" | "ended")
                ),
                crate::dedicated::fault(
                    409,
                    "already_connected",
                    "Release your current server lease first."
                )
            );
            let (seat, session_id, key, until) =
                recovery::claim(&p, &launch_id, &launch, &id, &claim)?;
            exp = until;
            lease_id = Some(key);
            seat_id = Some(seat);
            claim_hash = Some(hash(&claim));
            Request {
                action: Action::Resume,
                target: Some(Target {
                    session_id,
                    player_id: None,
                }),
                activity: None,
            }
        }
    };
    dedicated::check_request(&p, &launch, &body)?;
    let state = p.controller.snapshot();
    let instance = state
        .games
        .get(launch.runtime_id())
        .ok_or_else(|| fault(409, "acquire the game backend first"))?;
    let data = p.db.read()?;
    let attempt = Attempt {
        identity: Identity {
            deployment_id: launch.deployment.clone(),
            iss: format!("https://{}", p.domain()),
            aud: "infuser-server-connection".into(),
            iat: now(),
            exp,
            seat_id,
            group_id: data.deployment_group(launch.runtime_id()).into(),
            app_id: launch.app.clone(),
            build_id: launch.build.clone(),
            instance_id: instance.attempt.clone(),
            launch_id: launch_id.clone(),
            connection_id: id.clone(),
            player_id: if launch.guest {
                format!("guest-{launch_id}")
            } else {
                data.player_id(&launch.email)
            },
            name: if launch.guest {
                "Guest".into()
            } else {
                data.members[&launch.email].name.clone()
            },
            guest: launch.guest,
            request: body,
        },
        result_until: None,
        claim_hash,
        lease_id: lease_id.ok_or_else(|| fault(409, "acquire the game backend first"))?,
        state: ConnectionState::Pending,
        error: None,
        updated: now(),
        session: None,
        admission: None,
    };
    validate(&p, &h, &attempt)?;
    let response = reply(view(&attempt));
    p.connections
        .lock()
        .unwrap()
        .insert(id, attempt)
        .map_err(|_| capacity_error())?;
    Ok(response)
}

pub(super) async fn status(
    State(p): State<Platform>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Answer {
    Ok(reply(view(&owned(&p, &h, &id)?.1)))
}

pub(super) async fn cancel(
    State(p): State<Platform>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Answer {
    p.origin(&h, host(&h))?;
    let _guard = p.publishing.lock().unwrap();
    owned(&p, &h, &id)?;
    let mut attempts = p.connections.lock().unwrap();
    attempts.finish(&id, ConnectionState::Cancelled, Some("cancelled"), now());
    if let Some(a) = attempts.0.get_mut(&id) {
        a.result_until = None;
    }
    Ok(reply(view(&attempts.0[&id])))
}

// Drop runs on failed upgrades, task cancellation and all forwarding error paths.
struct ConnectionGuard {
    p: Platform,
    id: String,
}
impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        let mut attempts = self.p.connections.lock().unwrap();
        attempts.finish(&self.id, ConnectionState::Closed, None, now());
        if let Some(attempt) = attempts.0.get(&self.id) {
            self.p
                .controller
                .timeline
                .record(super::telemetry::connection_event(
                    attempt,
                    "connection.end",
                ));
            tracing::info!(app_id = %attempt.identity.app_id, build_id = %attempt.identity.build_id,
                instance_id = %attempt.identity.instance_id, connection_id = %self.id,
                state = ?attempt.state, reason = ?attempt.error, "managed connection ended");
        }
    }
}
impl ConnectionGuard {
    fn fail(&self, code: &str) {
        self.p.connections.lock().unwrap().finish(
            &self.id,
            ConnectionState::Failed,
            Some(code),
            now(),
        );
    }
}

pub(super) async fn socket(
    State(p): State<Platform>,
    Path(id): Path<String>,
    h: HeaderMap,
    ws: WebSocketUpgrade,
) -> Answer {
    p.origin(&h, host(&h))?;
    let (launch_id, launch) = allowed(&p, &h)?;
    let connection =
        p.db.catalog()?
            .launch_build(&launch_id, &launch)?
            .manifest
            .server_connection
            .clone()
            .unwrap_or_default();
    let requested_protocols: Vec<_> = h
        .get("sec-websocket-protocol")
        .map(|v| {
            v.to_str()
                .unwrap_or("")
                .split(',')
                .map(str::trim)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    ensure!(
        requested_protocols == connection.protocols,
        fault(422, "WebSocket protocols must match the game declaration")
    );
    let attempt = {
        let _guard = p.publishing.lock().unwrap();
        let (_, attempt) = owned(&p, &h, &id)?;
        validate(&p, &h, &attempt)?;
        p.connections
            .lock()
            .unwrap()
            .claim(&id, now())
            .map_err(|_| fault(409, "connection attempt already consumed or expired"))?
    };
    let guard = ConnectionGuard {
        p: p.clone(),
        id: id.clone(),
    };
    let upstream = async {
        let state = p.controller.snapshot();
        let instance = state
            .games
            .get(attempt.identity.runtime_id())
            .ok_or_else(|| fault(410, "server ended"))?;
        ensure!(
            instance.attempt == attempt.identity.instance_id
                && instance.phase == crate::store::Phase::Ready,
            fault(410, "server instance ended")
        );
        let mut pipe = None;
        let stream: Box<dyn BackendIo>;
        let address;
        if instance.spec.network == crate::config::NetworkPolicy::Isolated {
            let permit = gameplay_pipe()?;
            let mut child = crate::docker::Docker {
                settings: p.config().controller.clone(),
            }
            .pipe(
                attempt.identity.runtime_id(),
                instance,
                &state.owner,
                "gameplay",
            )
            .await?;
            stream = Box::new(tokio::io::join(
                child.stdout.take().unwrap(),
                child.stdin.take().unwrap(),
            ));
            pipe = Some((child, permit));
            address = std::net::SocketAddr::from(([127, 0, 0, 1], 8080));
        } else {
            address = p
                .controller
                .web_address(attempt.identity.runtime_id(), &instance.attempt)?;
            let tcp = tokio::net::TcpStream::connect(address).await?;
            tcp.set_nodelay(true)?;
            stream = Box::new(tcp);
        }
        // The engine supplies this address; the browser cannot select an upstream,
        // path, forwarding headers, credentials, or a destination outside its game.
        let mut request = format!("ws://{address}{}", connection.path).into_client_request()?;
        request.headers_mut().insert(
            "x-infuser-connection",
            p.connection_signer.sign(&attempt.identity)?.parse()?,
        );
        if !connection.protocols.is_empty() {
            request.headers_mut().insert(
                "sec-websocket-protocol",
                connection.protocols.join(", ").parse()?,
            );
        }
        let limits = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
            .max_message_size(Some(connection.max_message_bytes))
            .max_frame_size(Some(connection.max_message_bytes))
            .max_write_buffer_size((connection.max_message_bytes * 2).max(262144));
        let (socket, response) =
            tokio_tungstenite::client_async_with_config(request, stream, Some(limits)).await?;
        let protocol = response
            .headers()
            .get("sec-websocket-protocol")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        ensure!(
            protocol
                .as_ref()
                .is_none_or(|p| connection.protocols.contains(p)),
            fault(502, "backend selected an undeclared WebSocket protocol")
        );
        Ok::<_, anyhow::Error>((socket, protocol, pipe))
    };
    let (upstream, protocol, pipe) = match timeout(Duration::from_secs(10), upstream).await {
        Ok(Ok(upstream)) => upstream,
        outcome => {
            // Browser WebSocket errors hide the HTTP body. Keep the code on the attempt.
            if let Ok(Err(error)) = outcome
                && let Some(fault) = error.downcast_ref::<crate::dedicated::Fault>()
            {
                guard.fail(fault.code);
                return Err(error.into());
            }
            let reason = p
                .connections
                .lock()
                .unwrap()
                .0
                .get(&id)
                .and_then(|a| a.admission.clone())
                .filter(|v| v != "accepted")
                .unwrap_or_else(|| "backend_unavailable".into());
            guard.fail(&reason);
            return Err(fault(503, "game connection unavailable").into());
        }
    };
    {
        let _lock = p.publishing.lock().unwrap();
        if validate(&p, &h, &attempt).is_err()
            || p.connections
                .lock()
                .unwrap()
                .0
                .get(&id)
                .is_none_or(|a| a.state != ConnectionState::Connecting)
        {
            guard.fail("authorization_ended");
            return Err(fault(410, "connection authorization ended").into());
        }
        let admitted = p
            .connections
            .lock()
            .unwrap()
            .0
            .get(&id)
            .is_some_and(|a| a.admission.as_deref() == Some("accepted") && a.session.is_some());
        if !admitted {
            guard.fail("admission_missing");
            return Err(fault(502, "backend did not confirm admission").into());
        }
    }
    Ok(ws
        .protocols(protocol)
        .max_message_size(connection.max_message_bytes)
        .max_frame_size(connection.max_message_bytes)
        .max_write_buffer_size((connection.max_message_bytes * 2).max(262144))
        .on_upgrade(move |client| async move {
            let mut attempt = attempt;
            {
                let _lock = p.publishing.lock().unwrap();
                let saved = p.connections.lock().unwrap().0.get(&id).cloned();
                let Some(saved) = saved.filter(|a| a.state == ConnectionState::Connecting) else {
                    return;
                };
                attempt.session = saved.session;
                if validate(&p, &h, &attempt).is_err() || recovery::attach(&p, &attempt).is_err() {
                    guard.fail("authorization_ended");
                    return;
                }
                attempt.state = ConnectionState::Connected;
                p.connections
                    .lock()
                    .unwrap()
                    .finish(&id, ConnectionState::Connected, None, now());
            }
            p.controller
                .timeline
                .record(super::telemetry::connection_event(
                    &attempt,
                    "connection.open",
                ));
            tracing::info!(app_id = %attempt.identity.app_id, build_id = %attempt.identity.build_id,
                instance_id = %attempt.identity.instance_id, connection_id = %id,
                "managed connection established");
            let outcome = proxy(client, upstream, &p, &h, &attempt, pipe.is_some()).await;
            if matches!(
                outcome,
                Ok(End::Interrupted) | Err("connection_lost" | "connection_timeout")
            ) {
                let lost_at = now();
                let _lock = p.publishing.lock().unwrap();
                let connected = p
                    .connections
                    .lock()
                    .unwrap()
                    .0
                    .get(&id)
                    .is_some_and(|a| a.state == ConnectionState::Connected);
                if connected
                    && validate(&p, &h, &attempt).is_ok()
                    && let Ok((_, launch)) = allowed(&p, &h)
                {
                    match recovery::park(&p, &attempt, launch, lost_at) {
                        Ok(()) => {
                            let grace = if attempt.identity.seat_id.is_some() {
                                crate::dedicated::RECOVERY_SECONDS
                            } else {
                                crate::dedicated::RECONNECT_SECONDS
                            };
                            if let Some(a) = p.connections.lock().unwrap().0.get_mut(&id) {
                                a.result_until = Some(lost_at + grace);
                            }
                        }
                        Err(error) => {
                            tracing::warn!(%error,"could not preserve the reconnect window")
                        }
                    }
                }
            }
            if let Err(code) = outcome {
                guard.fail(code);
            }
            drop(pipe);
            drop(guard);
        })
        .into_response())
}

enum End {
    Left,
    Interrupted,
}
async fn proxy(
    mut client: WebSocket,
    mut upstream: Backend,
    p: &Platform,
    h: &HeaderMap,
    attempt: &Attempt,
    piped: bool,
) -> std::result::Result<End, &'static str> {
    let mut check_at = Instant::now();
    let mut last_pong = Instant::now();
    let mut last_upstream = Instant::now();
    // Start a full lease only once both upgrades and admission succeeded.
    let mut renewed: Option<Instant> = None;
    let renewal = Duration::from_secs((p.config().controller.lease_seconds / 3).min(15));
    loop {
        // Check deadlines between frames; a busy sender cannot starve access checks.
        // Leave the two data directions unbiased so neither can starve the other.
        if Instant::now() >= check_at {
            if last_pong.elapsed() > Duration::from_secs(30)
                || last_upstream.elapsed() > Duration::from_secs(30)
            {
                return Err("connection_timeout");
            }
            {
                let _lock = p.publishing.lock().unwrap();
                validate(p, h, attempt).map_err(|_| "authorization_ended")?;
                if p.connections
                    .lock()
                    .unwrap()
                    .0
                    .get(&attempt.identity.connection_id)
                    .is_none_or(|a| a.state != ConnectionState::Connected)
                {
                    return Err("cancelled");
                }
                let directory = p.dedicated.lock().unwrap();
                let report = directory
                    .0
                    .get(attempt.identity.runtime_id())
                    .ok_or("session_ended")?;
                if report.scope.instance_id != attempt.identity.instance_id
                    || report.seen + crate::dedicated::REPORT_SECONDS <= now()
                {
                    return Err("platform_unreachable");
                }
                if !report
                    .sessions
                    .values()
                    .any(|s| s.connections.contains(&attempt.identity.connection_id))
                {
                    return Err("session_ended");
                }
                drop(directory);
                // Keep short leases alive until the liveness deadline above.
                // Otherwise a silent network loss can expire a lease before
                // we detect the disconnect and protect the reservation.
                if renewed.is_none_or(|t| t.elapsed() >= renewal) {
                    p.refresh_locked(&attempt.identity.launch_id)
                        .map_err(|_| "authorization_ended")?;
                    let (_, launch) = allowed(p, h).map_err(|_| "authorization_ended")?;
                    p.controller
                        .lease(
                            launch.runtime_id(),
                            &attempt.lease_id,
                            launch.lease_token.as_deref().ok_or("authorization_ended")?,
                            "renew",
                            now(),
                        )
                        .map_err(|_| "authorization_ended")?;
                    renewed = Some(Instant::now());
                }
            }
            timeout(
                Duration::from_secs(3),
                client.send(Message::Ping(Vec::new().into())),
            )
            .await
            .map_err(|_| "connection_timeout")?
            .map_err(|_| "connection_lost")?;
            timeout(
                Duration::from_secs(3),
                upstream.send(Upstream::Ping(Vec::new().into())),
            )
            .await
            .map_err(|_| "connection_timeout")?
            .map_err(|_| "connection_lost")?;
            check_at = Instant::now() + Duration::from_secs(2);
        }
        tokio::select! {
            _ = tokio::time::sleep_until(check_at) => {},
            frame = client.next() => {
                let frame = frame.ok_or("connection_lost")?.map_err(|_| "connection_lost")?;
                let frame = match frame {
                    Message::Text(v) => Upstream::Text(v.to_string().into()),
                    Message::Binary(v) => Upstream::Binary(v),
                    Message::Pong(_) => {last_pong = Instant::now(); continue;},
                    Message::Ping(_) => continue,
                    Message::Close(v) => {
                        let end=if v.as_ref().is_some_and(|f|f.code==1000){End::Left}else{End::Interrupted};
                        let close = v.map(|v| tokio_tungstenite::tungstenite::protocol::CloseFrame {code:v.code.into(), reason:v.reason.to_string().into()});
                        let _ = timeout(Duration::from_secs(3), async {
                            upstream.send(Upstream::Close(close)).await?;
                            // Flushing a pipe only writes to the Docker CLI. Give it
                            // time to deliver a clean leave before killing the bridge.
                            if piped {
                                while let Some(Ok(frame))=upstream.next().await {
                                    if frame.is_close() {break;}
                                }
                            }
                            Ok::<_,tokio_tungstenite::tungstenite::Error>(())
                        }).await;
                        return Ok(end);
                    },
                };
                timeout(Duration::from_secs(3), upstream.send(frame)).await.map_err(|_| "connection_timeout")?.map_err(|_| "connection_lost")?;
            }
            frame = upstream.next() => {
                let frame = frame.ok_or("connection_lost")?.map_err(|_| "connection_lost")?;
                last_upstream = Instant::now();
                let frame = match frame {
                    Upstream::Text(v) => Message::Text(v.to_string().into()),
                    Upstream::Binary(v) => Message::Binary(v),
                    Upstream::Close(v) => {
                        let close = v.map(|v| axum::extract::ws::CloseFrame {code:v.code.into(), reason:v.reason.to_string().into()});
                        let _ = timeout(Duration::from_secs(3), client.send(Message::Close(close))).await;
                        return Ok(End::Left);
                    },
                    _ => continue,
                };
                timeout(Duration::from_secs(3), client.send(frame)).await.map_err(|_| "connection_timeout")?.map_err(|_| "connection_lost")?;
            }
        }
    }
}
