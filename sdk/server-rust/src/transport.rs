use crate::{Frame, Game, api::Api, host::Host};
use anyhow::{Context, Result};
use axum::{
    Router,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::get,
};
use std::{
    env,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
    sync::{mpsc, oneshot},
    time::{MissedTickBehavior, interval, timeout},
};

pub(crate) struct Upgrade {
    pub player: crate::Player,
    pub id: String,
    pub connection: String,
    pub limit: usize,
    pub resumed: bool,
    pub protocols: Vec<String>,
}

pub(crate) enum Event {
    Open {
        proof: String,
        path: String,
        deadline: Instant,
        reply: oneshot::Sender<Upgrade>,
    },
    Attach(Upgrade, Box<WebSocket>),
    Input {
        id: String,
        connection: String,
        frame: Result<Frame, Option<Instant>>,
    },
}

#[derive(Clone)]
struct Gateway {
    health: String,
    ready: Arc<AtomicBool>,
    events: mpsc::Sender<Event>,
}

async fn request(
    State(g): State<Gateway>,
    uri: Uri,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
) -> Response {
    if !g.ready.load(Ordering::Relaxed) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let Ok(ws) = ws else {
        return if uri.path() == g.health {
            StatusCode::OK
        } else {
            StatusCode::NOT_FOUND
        }
        .into_response();
    };
    let mut proofs = headers.get_all("x-infuser-connection").iter();
    let Some(proof) = proofs
        .next()
        .and_then(|v| v.to_str().ok())
        .filter(|s| s.len() <= 8192)
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if proofs.next().is_some() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let (reply, rx) = oneshot::channel();
    let deadline = Instant::now() + Duration::from_secs(4);
    if g.events
        .try_send(Event::Open {
            proof: proof.into(),
            path: uri.to_string(),
            deadline,
            reply,
        })
        .is_err()
    {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let Ok(Ok(upgrade)) = tokio::time::timeout_at(deadline.into(), rx).await else {
        return StatusCode::CONFLICT.into_response();
    };
    ws.max_message_size(upgrade.limit)
        .max_frame_size(upgrade.limit)
        .protocols(upgrade.protocols.clone())
        .on_upgrade(move |socket| async move {
            let _ = g
                .events
                .send(Event::Attach(upgrade, Box::new(socket)))
                .await;
        })
}

pub(crate) async fn pump(
    mut socket: WebSocket,
    mut out: mpsc::Receiver<Frame>,
    tx: mpsc::Sender<Event>,
    id: String,
    connection: String,
) {
    // The gateway keeps sending control frames during quiet gameplay.
    let mut last_read = Instant::now();
    let clean = loop {
        tokio::select! {
            _=tokio::time::sleep_until((last_read+Duration::from_secs(30)).into())=>break false,
            message=socket.recv()=>{
                last_read=Instant::now();
                let frame=match message{
                    Some(Ok(Message::Text(text)))=>Frame::Text(text.to_string()),
                    Some(Ok(Message::Binary(bytes)))=>Frame::Binary(bytes.to_vec()),
                    Some(Ok(Message::Close(close)))=>{
                        // One more poll flushes tungstenite's queued close reply.
                        let _=timeout(Duration::from_millis(300),socket.recv()).await;
                        break close.is_some_and(|c|c.code==1000);
                    }
                    // Tungstenite responds to ping when polled, even on an idle turn.
                    Some(Ok(Message::Ping(_) | Message::Pong(_)))=>continue,
                    _=>break false,
                };
                if tx.try_send(Event::Input{id:id.clone(),connection:connection.clone(),frame:Ok(frame)}).is_err(){break false;}
            }
            Some(frame)=out.recv()=>{
                let message=match frame {Frame::Text(text)=>Message::Text(text.into()),Frame::Binary(bytes)=>Message::Binary(bytes.into())};
                if !matches!(timeout(Duration::from_secs(3),socket.send(message)).await,Ok(Ok(()))) {break false;}
            }
        }
    };
    let _ = tx
        .send(Event::Input {
            id,
            connection,
            frame: Err((!clean).then(Instant::now)),
        })
        .await;
}

/// Run the health endpoint and WebSocket server inside an Infuser executable
/// container. Exits on SIGTERM or loss of coordinator authority.
pub fn run(game: impl Game) -> Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(serve(game))
}

async fn serve(game: impl Game) -> Result<()> {
    let port = env::var("PORT")?.parse::<u16>()?;
    let health = env::var("INFUSER_HEALTH_PATH")?;
    let api = Api::from_env()?;
    let ready = Arc::new(AtomicBool::new(api.is_none()));
    let (tx, mut rx) = mpsc::channel(64);
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let gateway = Gateway {
        health,
        ready: ready.clone(),
        events: tx.clone(),
    };
    let router = Router::new().fallback(get(request)).with_state(gateway);
    let mut term = signal(SignalKind::terminate())?;
    let mut web = tokio::spawn(async move { axum::serve(listener, router).await });
    let Some(api) = api else {
        tokio::select! {_=term.recv()=>{},result=web=>result??}
        return Ok(());
    };
    let mut host = Host::new(game, api);
    let mut tick = interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut last_contact = Instant::now();
    let mut next = last_contact;
    let mut report = last_contact;
    let result = loop {
        if host.retired() {
            break Ok(());
        }
        tokio::select! {
            _=term.recv()=>break Ok(()),
            result=&mut web=>break result.context("server stopped")?.map_err(anyhow::Error::from),
            Some(event)=rx.recv()=>host.handle(event,&tx).await,
            _=tick.tick()=>{
                let now=Instant::now();
                if now.duration_since(last_contact)>=Duration::from_secs(45){
                    break Err(anyhow::anyhow!("lost session coordinator"));
                }
                host.tick();
                if now>=report{
                    let sync=now>=next;
                    if host.sync(sync).await.is_ok(){
                        if sync{
                            ready.store(true,Ordering::Relaxed);
                            last_contact=Instant::now();
                            next=last_contact+Duration::from_secs(10);
                        }
                        report=now+Duration::from_millis(250);
                    }else{
                        next=Instant::now()+Duration::from_millis(500);
                        report=next;
                    }
                }
            }
        }
    };
    web.abort();
    host.stop();
    result
}
