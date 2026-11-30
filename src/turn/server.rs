//! Embedded TURN server. One process, the same secret and ports as coturn.

use crate::{
    config::{Config, TurnEngine},
    turn::{
        auth::RestAuth,
        book::{Book, Snapshot},
        ipc::Admission,
        listen::UdpListener,
        metrics::RelayMetrics,
        relay::{Generator, Pool},
        tcp::TcpTurn,
    },
};
use anyhow::{Context, Result, bail};
use std::{
    net::{Ipv4Addr, SocketAddr},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::net::{TcpListener, UdpSocket};
use turn::server::{
    Server,
    config::{ConnConfig, ServerConfig},
};

pub struct Params {
    pub secret: Vec<u8>,
    pub realm: String,
    pub listen_ip: Ipv4Addr,
    pub listen_port: u16,
    pub public_ip: Ipv4Addr,
    pub relay_start: u16,
    pub relay_end: u16,
    pub udp: bool,
    pub tcp: bool,
    pub admit: Arc<Admission>,
    pub metrics_path: Option<std::path::PathBuf>,
    pub socket: Option<std::path::PathBuf>,
}

pub const OTHER_ENGINE_EXIT: i32 = 78;

pub struct Running {
    pub port: u16,
    servers: Vec<Arc<Server>>,
    tcp: Vec<Arc<TcpTurn>>,
    book: Arc<Book>,
    metrics: Arc<RelayMetrics>,
    pub admission_generation: tokio::sync::watch::Receiver<u64>,
}

impl Running {
    pub fn snapshot(&self) -> Snapshot {
        self.book.snapshot()
    }

    pub fn metrics(&self) -> &RelayMetrics {
        &self.metrics
    }

    pub async fn close(self) -> Result<()> {
        for server in self.servers {
            server
                .close()
                .await
                .map_err(|error| anyhow::anyhow!(error))?;
        }
        for listener in self.tcp {
            listener.shutdown().await;
        }
        Ok(())
    }
}

pub async fn start(params: Params) -> Result<Running> {
    if !params.udp && !params.tcp {
        bail!("embedded TURN needs a UDP or TCP listener");
    }
    if params.secret.len() < 32 {
        bail!("TURN shared secret is too short");
    }
    let metrics = Arc::new(RelayMetrics::new());
    let book = Arc::new(Book::new(Arc::clone(&metrics), params.metrics_path.clone()));
    book.set_public_ip(std::net::IpAddr::V4(params.public_ip));
    let mut nonce_key = [0u8; 32];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce_key)
        .map_err(|error| anyhow::anyhow!("TURN nonce key: {error}"))?;
    turn::server::ensure_nonce_key(&nonce_key).map_err(|error| anyhow::anyhow!(error))?;
    turn::server::set_relay_hook(crate::turn::relay::account_relay);
    let exporting = Arc::clone(&book);
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        tick.tick().await;
        loop {
            tick.tick().await;
            exporting.export();
        }
    });
    let (leave_tx, mut leave_rx) = tokio::sync::mpsc::unbounded_channel();
    let (generation_tx, generation_rx) = tokio::sync::watch::channel(0);
    if let Some(path) = params.socket.clone() {
        crate::turn::ipc::link(
            path,
            Arc::clone(&params.admit),
            Arc::clone(&book),
            leave_tx,
            generation_tx,
        );
    }
    crate::turn::deny::install(
        std::net::IpAddr::V4(params.public_ip),
        params.relay_start,
        params.relay_end,
    );
    let auth: Arc<dyn turn::auth::AuthHandler + Send + Sync> = Arc::new(RestAuth::new(
        params.secret.clone(),
        Arc::clone(&params.admit),
    ));
    let pool = Arc::new(Pool::new(
        params.listen_ip,
        params.public_ip,
        params.relay_start,
        params.relay_end,
        Arc::clone(&book),
        Arc::clone(&metrics),
    ));
    let mut port = params.listen_port;
    let mut servers = Vec::new();
    let mut tcp_listeners = Vec::new();
    // A configured port is one UDP bind, then `TcpTurn::bind`, and a conflict
    // is an error. Port 0 with both transports retries: the kernel's number is
    // not reserved for TCP until a TCP socket holds it.
    let mut held_tcp = None;
    let udp_socket = if params.udp && params.tcp && params.listen_port == 0 {
        let (socket, listener, chosen) = bind_ephemeral_pair(params.listen_ip).await?;
        port = chosen;
        held_tcp = Some(listener);
        Some(socket)
    } else if params.udp {
        let socket = UdpSocket::bind((params.listen_ip, params.listen_port)).await?;
        port = socket.local_addr()?.port();
        Some(socket)
    } else {
        None
    };
    if let Some(socket) = udp_socket {
        let pending = Arc::new(Mutex::new(None));
        let server = Server::new(ServerConfig {
            conn_configs: vec![ConnConfig {
                conn: Arc::new(UdpListener::new(
                    socket,
                    Arc::clone(&pending),
                    Arc::clone(&book),
                )),
                relay_addr_generator: Box::new(Generator::new(Arc::clone(&pool), pending)),
            }],
            realm: params.realm.clone(),
            auth_handler: Arc::clone(&auth),
            channel_bind_timeout: Duration::from_secs(0),
            alloc_close_notify: None,
        })
        .await
        .map_err(|error| anyhow::anyhow!(error))?;
        servers.push(Arc::new(server));
    }
    if params.tcp {
        let pending = Arc::new(Mutex::new(None));
        let tcp = match held_tcp {
            Some(listener) => TcpTurn::from_listener(
                listener,
                Arc::clone(&pending),
                Arc::clone(&book),
                Arc::clone(&metrics),
            )?,
            None => {
                TcpTurn::bind(
                    SocketAddr::from((params.listen_ip, port)),
                    Arc::clone(&pending),
                    Arc::clone(&book),
                    Arc::clone(&metrics),
                )
                .await?
            }
        };
        port = tcp.port();
        let tcp = Arc::new(tcp);
        tcp_listeners.push(Arc::clone(&tcp));
        let finished = tcp.take_finished();
        let (closed_tx, mut closed_rx) =
            tokio::sync::mpsc::channel::<turn::allocation::AllocationInfo>(32);
        let closing = Arc::clone(&tcp);
        tokio::spawn(async move {
            while let Some(info) = closed_rx.recv().await {
                closing.allocation_closed(info.five_tuple.src_addr);
            }
        });
        let server = Arc::new(
            Server::new(ServerConfig {
                conn_configs: vec![ConnConfig {
                    conn: tcp,
                    relay_addr_generator: Box::new(Generator::new(Arc::clone(&pool), pending)),
                }],
                realm: params.realm,
                auth_handler: auth,
                channel_bind_timeout: Duration::from_secs(0),
                alloc_close_notify: Some(closed_tx),
            })
            .await
            .map_err(|error| anyhow::anyhow!(error))?,
        );
        if let Some(mut finished) = finished {
            let server = Arc::clone(&server);
            tokio::spawn(async move {
                while let Some(addr) = finished.recv().await {
                    let _ = server.delete_allocations_from(addr).await;
                }
            });
        }
        servers.push(server);
    }
    let dropping = servers.clone();
    tokio::spawn(async move {
        while let Some(peer) = leave_rx.recv().await {
            for server in &dropping {
                let _ = server.delete_allocations_by_peer(&peer).await;
            }
        }
    });
    Ok(Running {
        port,
        servers,
        tcp: tcp_listeners,
        book,
        metrics,
        admission_generation: generation_rx,
    })
}

/// Pick one ephemeral port that both UDP and TCP can hold. The TCP listener
/// stays open across the UDP bind, so nothing else can take that TCP port in
/// between. A configured `listen_port` does not use this.
async fn bind_ephemeral_pair(ip: Ipv4Addr) -> Result<(UdpSocket, TcpListener, u16)> {
    const ATTEMPTS: u32 = 8;
    let mut failure = None;
    for _ in 0..ATTEMPTS {
        let listener = TcpListener::bind((ip, 0)).await?;
        let port = listener.local_addr()?.port();
        match UdpSocket::bind((ip, port)).await {
            Ok(socket) => return Ok((socket, listener, port)),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                failure = Some(error);
            }
            Err(error) => return Err(error.into()),
        }
    }
    match failure {
        Some(error) => Err(error).context("TURN listener could not share one ephemeral port"),
        None => bail!("TURN listener could not share one ephemeral port"),
    }
}

pub async fn run(config: &Path) -> Result<()> {
    let loaded = Config::load(config)?;
    let turn = loaded
        .controller
        .turn
        .as_ref()
        .context("embedded TURN is not configured")?;
    if turn.engine != TurnEngine::Embedded {
        tracing::error!(
            "controller.turn.engine is not embedded; the coturn container keeps these ports"
        );
        std::process::exit(OTHER_ENGINE_EXIT);
    }
    let secret = std::fs::read_to_string(&turn.secret_file)?;
    let secret = secret.trim().as_bytes().to_vec();
    let (listen_port, udp, tcp) = listen_shape(&turn.urls)?;
    let socket = turn
        .socket
        .clone()
        .unwrap_or_else(|| loaded.controller.state_dir.join("turn.sock"));
    let admit = Admission::new();
    let metrics_path = loaded.controller.state_dir.join("turn-relay.prom");
    let running = start(Params {
        secret,
        realm: loaded.controller.domain.clone(),
        listen_ip: turn.listen_ip.context("embedded TURN needs listen_ip")?,
        listen_port,
        public_ip: turn.public_ip.context("embedded TURN needs public_ip")?,
        relay_start: turn.relay_port_start,
        relay_end: turn.relay_port_end,
        udp,
        tcp,
        admit,
        metrics_path: Some(metrics_path),
        socket: Some(socket),
    })
    .await?;
    let fingerprint = loaded.controller.state_dir.join("turn.fingerprint");
    if let Err(error) =
        crate::private_file::replace(fingerprint.as_path(), super::FINGERPRINT.as_bytes())
    {
        tracing::error!(%error, "embedded relay fingerprint was not saved");
        running
            .metrics()
            .fingerprint_errors
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    tracing::info!(port = running.port, "embedded TURN listening");
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result?,
        _ = terminate.recv() => {}
    }
    running.close().await?;
    Ok(())
}

pub fn listen_shape(urls: &[String]) -> Result<(u16, bool, bool)> {
    let mut port = None;
    let mut udp = false;
    let mut tcp = false;
    for url in urls {
        let endpoint = url
            .strip_prefix("turn:")
            .or_else(|| url.strip_prefix("turns:"))
            .context("TURN URL")?;
        let (address, transport) = endpoint
            .split_once('?')
            .unwrap_or((endpoint, "transport=udp"));
        let found: u16 = address
            .rsplit_once(':')
            .and_then(|(_, port)| port.parse().ok())
            .context("TURN URL port")?;
        if let Some(current) = port
            && current != found
        {
            bail!("TURN URLs must share one listener port");
        }
        port = Some(found);
        match transport {
            "transport=udp" => udp = true,
            "transport=tcp" => tcp = true,
            _ => bail!("invalid TURN transport"),
        }
    }
    Ok((port.context("TURN listener port")?, udp, tcp))
}

/// The updater restarts the relay only when this release's relay code differs.
pub fn restart_needed(previous: Option<&str>, current: Option<&str>, embedded: bool) -> bool {
    embedded && current.is_some() && previous != current
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::turn::auth::credential;
    use std::{
        collections::VecDeque,
        net::{IpAddr, Ipv4Addr},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use turn::client::{Client, ClientConfig};
    use util::Conn;

    #[test]
    fn the_unit_does_not_restart_when_this_is_not_the_embedded_engine() {
        let unit = include_str!("../../deploy/infuser-turn.service");
        assert!(unit.contains("RestartPreventExitStatus=78"));
        assert!(unit.contains("StartLimitIntervalSec=60"));
        assert!(unit.contains("StartLimitBurst=5"));
        assert!(unit.contains("StateDirectory=infuser"));
        assert!(unit.contains("ReadWritePaths=/var/lib/infuser"));
        assert!(unit.contains("infuser-turn-state.conf"));
        let drop_in = include_str!("../../deploy/infuser-turn-state.conf");
        assert!(drop_in.contains("StateDirectory=\n"));
        assert!(drop_in.contains("ReadWritePaths=\n"));
        assert!(drop_in.contains("ReadWritePaths=/srv/infuser-data/state"));
        assert_eq!(OTHER_ENGINE_EXIT, 78);
    }

    #[test]
    fn a_racing_listener_keeps_the_nonce_key_already_installed() {
        let mut threads = Vec::new();
        for seed in 0..8u8 {
            threads.push(std::thread::spawn(move || {
                let key = [seed; 32];
                turn::server::ensure_nonce_key(&key).expect("an installed nonce key stays");
            }));
        }
        for thread in threads {
            thread.join().unwrap();
        }
    }

    #[test]
    fn fingerprint_changes_are_the_only_relay_restarts() {
        assert!(!restart_needed(Some("a"), Some("a"), true));
        assert!(restart_needed(Some("a"), Some("b"), true));
        assert!(restart_needed(None, Some("b"), true));
        assert!(!restart_needed(Some("a"), Some("b"), false));
        assert!(!restart_needed(None, None, true));
    }

    #[tokio::test]
    async fn allocate_permission_and_relay() {
        let secret = b"0123456789abcdef0123456789abcdef".to_vec();
        let running = start(Params {
            secret: secret.clone(),
            realm: "turn.test".into(),
            listen_ip: Ipv4Addr::LOCALHOST,
            listen_port: 0,
            public_ip: Ipv4Addr::LOCALHOST,
            // Below Linux's ephemeral range (32768–60999), and disjoint from
            // the other relay suites, so a parallel `bind(0)` cannot take one.
            relay_start: 25_100,
            relay_end: 25_120,
            udp: true,
            tcp: true,
            admit: {
                let admitted = Admission::new();
                admitted.replace(["alpha".into(), "beta".into()].into());
                admitted
            },
            metrics_path: None,
            socket: None,
        })
        .await
        .unwrap();
        let port = running.port;
        let expires = crate::controller::now() + 3600;
        let alpha = client(&secret, &format!("{expires}:alpha"), port).await;
        let beta = client(&secret, &format!("{expires}:beta"), port).await;
        let alpha_relay = alpha.allocate().await.unwrap();
        let beta_relay = beta.allocate().await.unwrap();
        let beta_addr = beta_relay.local_addr().unwrap();
        let alpha_addr = alpha_relay.local_addr().unwrap();
        alpha_relay.send_to(b"one", beta_addr).await.unwrap();
        beta_relay.send_to(b"two", alpha_addr).await.unwrap();
        let mut buf = [0u8; 16];
        let (size, _) = alpha_relay.recv_from(&mut buf).await.unwrap();
        assert_eq!(&buf[..size], b"two");
        alpha_relay.send_to(b"one", beta_addr).await.unwrap();
        let (size, _) = beta_relay.recv_from(&mut buf).await.unwrap();
        assert_eq!(&buf[..size], b"one");
        let carrying = running
            .snapshot()
            .peers
            .iter()
            .filter(|peer| peer.packets > 0)
            .count();
        assert!(carrying >= 1);
        let rejected = client(&secret, &format!("{expires}:gamma"), port).await;
        assert!(rejected.allocate().await.is_err());
        running.close().await.unwrap();
    }

    #[tokio::test]
    async fn two_allocations_exchange_through_the_public_address_without_hairpin() {
        let secret = b"0123456789abcdef0123456789abcdef".to_vec();
        let public = Ipv4Addr::new(203, 0, 113, 10);
        let running = start(Params {
            secret: secret.clone(),
            realm: "turn.test".into(),
            listen_ip: Ipv4Addr::LOCALHOST,
            listen_port: 0,
            public_ip: public,
            relay_start: 25_180,
            relay_end: 25_200,
            udp: true,
            tcp: false,
            admit: {
                let admitted = Admission::new();
                admitted.replace(["alpha".into(), "beta".into()].into());
                admitted
            },
            metrics_path: None,
            socket: None,
        })
        .await
        .unwrap();
        let port = running.port;
        let expires = crate::controller::now() + 3600;
        let alpha_tap = Tap::bind().await;
        let beta_tap = Tap::bind().await;
        let alpha = open_client(
            &secret,
            &format!("{expires}:alpha"),
            port,
            Arc::clone(&alpha_tap),
        )
        .await;
        let beta = open_client(
            &secret,
            &format!("{expires}:beta"),
            port,
            Arc::clone(&beta_tap),
        )
        .await;
        let alpha_relay = alpha.allocate().await.unwrap();
        let beta_relay = beta.allocate().await.unwrap();
        let alpha_addr = alpha_relay.local_addr().unwrap();
        let beta_addr = beta_relay.local_addr().unwrap();
        assert_eq!(alpha_addr.ip(), IpAddr::V4(public));
        assert_eq!(beta_addr.ip(), IpAddr::V4(public));
        assert!((25_180..=25_200).contains(&alpha_addr.port()));
        assert_ne!(alpha_addr.port(), beta_addr.port());

        // The client installs a channel binding before it will send. Answer
        // that locally and keep the real request, so the server still has only
        // the permission and relays a Data indication.
        alpha_relay.send_to(b"perm-a", beta_addr).await.unwrap();
        beta_relay.send_to(b"perm-b", alpha_addr).await.unwrap();
        let server = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
        alpha_tap
            .send_indication(server, beta_addr, b"data-a")
            .await;
        beta_tap
            .send_indication(server, alpha_addr, b"data-b")
            .await;
        recv_payload(&beta_relay, b"data-a", alpha_addr).await;
        recv_payload(&alpha_relay, b"data-b", beta_addr).await;
        assert!(
            indication_peers(&beta_tap.inbound()).contains(&alpha_addr),
            "beta saw {}, expected a data indication from {alpha_addr}",
            describe(&beta_tap.inbound())
        );
        assert!(
            indication_peers(&alpha_tap.inbound()).contains(&beta_addr),
            "alpha saw {}, expected a data indication from {beta_addr}",
            describe(&alpha_tap.inbound())
        );
        for peer in indication_peers(&alpha_tap.inbound())
            .into_iter()
            .chain(indication_peers(&beta_tap.inbound()))
        {
            assert_eq!(peer.ip(), IpAddr::V4(public));
        }

        alpha_tap.release().await;
        beta_tap.release().await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        let mut alpha_saw_channel = false;
        let mut beta_saw_channel = false;
        loop {
            alpha_relay.send_to(b"chan-a", beta_addr).await.unwrap();
            beta_relay.send_to(b"chan-b", alpha_addr).await.unwrap();
            if let Some((payload, addr)) = try_recv(&alpha_relay).await
                && payload == b"chan-b"
            {
                assert_eq!(addr, beta_addr);
                alpha_saw_channel = true;
            }
            if let Some((payload, addr)) = try_recv(&beta_relay).await
                && payload == b"chan-a"
            {
                assert_eq!(addr, alpha_addr);
                beta_saw_channel = true;
            }
            if alpha_saw_channel
                && beta_saw_channel
                && channel_payloads(&alpha_tap.inbound())
                    .iter()
                    .any(|payload| payload == b"chan-b")
                && channel_payloads(&beta_tap.inbound())
                    .iter()
                    .any(|payload| payload == b"chan-a")
            {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "channel data did not arrive: alpha {} beta {}",
                describe(&alpha_tap.inbound()),
                describe(&beta_tap.inbound())
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        let snap = running.snapshot();
        let alpha_peer = snap.peers.iter().find(|peer| peer.peer == "alpha").unwrap();
        let beta_peer = snap.peers.iter().find(|peer| peer.peer == "beta").unwrap();
        assert!(alpha_peer.reached.iter().any(|name| name == "beta"));
        assert!(beta_peer.reached.iter().any(|name| name == "alpha"));
        assert!(alpha_peer.remotes.contains(&IpAddr::V4(public)));
        assert!(beta_peer.remotes.contains(&IpAddr::V4(public)));
        assert!(
            !alpha_peer
                .remotes
                .contains(&IpAddr::V4(Ipv4Addr::LOCALHOST))
        );
        assert!(!beta_peer.remotes.contains(&IpAddr::V4(Ipv4Addr::LOCALHOST)));

        assert!(
            alpha_relay
                .send_to(b"no", "10.1.2.3:9".parse().unwrap())
                .await
                .is_err()
        );
        assert!(
            alpha_relay
                .send_to(b"no", "127.0.0.2:9".parse().unwrap())
                .await
                .is_err()
        );
        assert!(
            alpha_relay
                .send_to(
                    b"no",
                    SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), beta_addr.port()),
                )
                .await
                .is_err()
        );
        running.close().await.unwrap();
    }

    #[tokio::test]
    async fn a_second_tcp_client_allocates_after_the_first_hangs_up() {
        let secret = b"0123456789abcdef0123456789abcdef".to_vec();
        let expires = crate::controller::now() + 3600;
        let running = relay(&secret).await;
        let first = tcp_client(&secret, &format!("{expires}:alpha"), running.port).await;
        first.allocate().await.unwrap();
        let _ = first.close().await;
        drop(first);
        let closed = async {
            loop {
                if !running
                    .snapshot()
                    .peers
                    .iter()
                    .any(|peer| peer.peer == "alpha")
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(2), closed)
            .await
            .expect("the first allocation did not close");
        let second = tcp_client(&secret, &format!("{expires}:beta"), running.port).await;
        second
            .allocate()
            .await
            .expect("TCP TURN stopped accepting after the first allocation");
        let _ = second.close().await;
        running.close().await.unwrap();
    }

    #[tokio::test]
    async fn closing_the_server_frees_the_tcp_port() {
        let secret = b"0123456789abcdef0123456789abcdef".to_vec();
        let running = relay(&secret).await;
        let port = running.port;
        running.close().await.unwrap();
        tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .await
            .expect("the TCP port was still taken");
    }

    async fn relay(secret: &[u8]) -> Running {
        start(Params {
            secret: secret.to_vec(),
            realm: "turn.test".into(),
            listen_ip: Ipv4Addr::LOCALHOST,
            listen_port: 0,
            public_ip: Ipv4Addr::LOCALHOST,
            relay_start: 25_140,
            relay_end: 25_160,
            udp: false,
            tcp: true,
            admit: {
                let admitted = Admission::new();
                admitted.replace(["alpha".into(), "beta".into()].into());
                admitted
            },
            metrics_path: None,
            socket: None,
        })
        .await
        .unwrap()
    }

    async fn tcp_client(secret: &[u8], username: &str, port: u16) -> Client {
        let conn = Arc::new(Framed::connect(format!("127.0.0.1:{port}").parse().unwrap()).await);
        let client = Client::new(ClientConfig {
            stun_serv_addr: format!("127.0.0.1:{port}"),
            turn_serv_addr: format!("127.0.0.1:{port}"),
            username: username.into(),
            password: credential(secret, username),
            realm: String::new(),
            software: String::new(),
            rto_in_ms: 100,
            conn,
            vnet: None,
        })
        .await
        .unwrap();
        client.listen().await.unwrap();
        client
    }

    struct Framed {
        local: SocketAddr,
        remote: SocketAddr,
        write: tokio::sync::Mutex<tokio::net::tcp::OwnedWriteHalf>,
        incoming: tokio::sync::Mutex<tokio::sync::mpsc::Receiver<Vec<u8>>>,
    }

    impl Framed {
        async fn connect(addr: SocketAddr) -> Self {
            let stream = tokio::net::TcpStream::connect(addr).await.unwrap();
            let local = stream.local_addr().unwrap();
            let remote = stream.peer_addr().unwrap();
            let (mut read, write) = stream.into_split();
            let (tx, rx) = tokio::sync::mpsc::channel(16);
            tokio::spawn(async move {
                loop {
                    let mut header = [0u8; 4];
                    if read.read_exact(&mut header).await.is_err() {
                        break;
                    }
                    let Some(total) = crate::turn::stun::tcp_frame_len(&header) else {
                        break;
                    };
                    let mut frame = vec![0u8; total];
                    frame[..4].copy_from_slice(&header);
                    if total > 4 && read.read_exact(&mut frame[4..]).await.is_err() {
                        break;
                    }
                    if tx.send(frame).await.is_err() {
                        break;
                    }
                }
            });
            Self {
                local,
                remote,
                write: tokio::sync::Mutex::new(write),
                incoming: tokio::sync::Mutex::new(rx),
            }
        }
    }

    #[async_trait::async_trait]
    impl Conn for Framed {
        async fn connect(&self, _addr: SocketAddr) -> util::Result<()> {
            Ok(())
        }
        async fn recv(&self, buf: &mut [u8]) -> util::Result<usize> {
            let (size, _) = self.recv_from(buf).await?;
            Ok(size)
        }
        async fn recv_from(&self, buf: &mut [u8]) -> util::Result<(usize, SocketAddr)> {
            let frame = self
                .incoming
                .lock()
                .await
                .recv()
                .await
                .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "closed"))?;
            if frame.len() > buf.len() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "frame too large",
                )
                .into());
            }
            buf[..frame.len()].copy_from_slice(&frame);
            Ok((frame.len(), self.remote))
        }
        async fn send(&self, buf: &[u8]) -> util::Result<usize> {
            self.send_to(buf, self.remote).await
        }
        async fn send_to(&self, buf: &[u8], _target: SocketAddr) -> util::Result<usize> {
            self.write.lock().await.write_all(buf).await?;
            Ok(buf.len())
        }
        fn local_addr(&self) -> util::Result<SocketAddr> {
            Ok(self.local)
        }
        fn remote_addr(&self) -> Option<SocketAddr> {
            Some(self.remote)
        }
        async fn close(&self) -> util::Result<()> {
            Ok(())
        }
        fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
            self
        }
    }

    async fn open_client(secret: &[u8], username: &str, port: u16, conn: Arc<Tap>) -> Client {
        let client = Client::new(ClientConfig {
            stun_serv_addr: format!("127.0.0.1:{port}"),
            turn_serv_addr: format!("127.0.0.1:{port}"),
            username: username.into(),
            password: credential(secret, username),
            realm: String::new(),
            software: String::new(),
            rto_in_ms: 200,
            conn,
            vnet: None,
        })
        .await
        .unwrap();
        client.listen().await.unwrap();
        client
    }

    struct Gate {
        hold_binds: bool,
        held: Vec<(Vec<u8>, SocketAddr)>,
        scripted: VecDeque<(Vec<u8>, SocketAddr)>,
    }

    struct Tap {
        inner: UdpSocket,
        gate: Mutex<Gate>,
        wake: tokio::sync::Notify,
        inbound: Mutex<Vec<Vec<u8>>>,
    }

    impl Tap {
        async fn bind() -> Arc<Self> {
            Arc::new(Self {
                inner: UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap(),
                gate: Mutex::new(Gate {
                    hold_binds: true,
                    held: Vec::new(),
                    scripted: VecDeque::new(),
                }),
                wake: tokio::sync::Notify::new(),
                inbound: Mutex::new(Vec::new()),
            })
        }

        fn inbound(&self) -> Vec<Vec<u8>> {
            self.inbound.lock().unwrap().clone()
        }

        async fn send_indication(&self, server: SocketAddr, peer: SocketAddr, payload: &[u8]) {
            self.inner
                .send_to(&send_indication(peer, payload), server)
                .await
                .unwrap();
        }

        async fn release(&self) {
            let held = {
                let mut gate = self.gate.lock().unwrap();
                gate.hold_binds = false;
                std::mem::take(&mut gate.held)
            };
            for (packet, addr) in held {
                self.inner.send_to(&packet, addr).await.unwrap();
            }
        }
    }

    #[async_trait::async_trait]
    impl Conn for Tap {
        async fn connect(&self, _addr: SocketAddr) -> util::Result<()> {
            Ok(())
        }
        async fn recv(&self, buf: &mut [u8]) -> util::Result<usize> {
            let (size, _) = self.recv_from(buf).await?;
            Ok(size)
        }
        async fn recv_from(&self, buf: &mut [u8]) -> util::Result<(usize, SocketAddr)> {
            loop {
                if let Some((packet, addr)) = self.gate.lock().unwrap().scripted.pop_front() {
                    buf[..packet.len()].copy_from_slice(&packet);
                    return Ok((packet.len(), addr));
                }
                tokio::select! {
                    biased;
                    _ = self.wake.notified() => {}
                    result = self.inner.recv_from(buf) => {
                        let (size, addr) = result?;
                        self.inbound.lock().unwrap().push(buf[..size].to_vec());
                        return Ok((size, addr));
                    }
                }
            }
        }
        async fn send(&self, buf: &[u8]) -> util::Result<usize> {
            self.send_to(buf, self.inner.local_addr()?).await
        }
        async fn send_to(&self, buf: &[u8], target: SocketAddr) -> util::Result<usize> {
            let hold = {
                let mut gate = self.gate.lock().unwrap();
                if gate.hold_binds && is_channel_bind(buf) {
                    gate.held.push((buf.to_vec(), target));
                    gate.scripted.push_back((channel_bind_success(buf), target));
                    true
                } else {
                    false
                }
            };
            if hold {
                self.wake.notify_one();
                return Ok(buf.len());
            }
            Ok(self.inner.send_to(buf, target).await?)
        }
        fn local_addr(&self) -> util::Result<SocketAddr> {
            Ok(self.inner.local_addr()?)
        }
        fn remote_addr(&self) -> Option<SocketAddr> {
            None
        }
        async fn close(&self) -> util::Result<()> {
            Ok(())
        }
        fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
            self
        }
    }

    fn channel_bind_success(request: &[u8]) -> Vec<u8> {
        let mut response = vec![0x01, 0x09, 0x00, 0x00, 0x21, 0x12, 0xa4, 0x42];
        response.extend_from_slice(&request[8..20]);
        response
    }

    /// SEND indication carrying `payload` for `peer`. No integrity: an
    /// indication is authorized by the allocation and its permission.
    fn send_indication(peer: SocketAddr, payload: &[u8]) -> Vec<u8> {
        let IpAddr::V4(ip) = peer.ip() else {
            panic!("relay test uses IPv4");
        };
        let xport = peer.port() ^ 0x2112;
        let mut xip = ip.octets();
        for (byte, mask) in xip.iter_mut().zip([0x21, 0x12, 0xa4, 0x42]) {
            *byte ^= mask;
        }
        let padded = payload.len().div_ceil(4) * 4;
        let mut packet = Vec::with_capacity(20 + 12 + 4 + padded);
        packet.extend_from_slice(&0x0016u16.to_be_bytes());
        packet.extend_from_slice(&((12 + 4 + padded) as u16).to_be_bytes());
        packet.extend_from_slice(&[0x21, 0x12, 0xa4, 0x42]);
        packet.extend_from_slice(&[0x3c; 12]);
        packet.extend_from_slice(&0x0012u16.to_be_bytes());
        packet.extend_from_slice(&8u16.to_be_bytes());
        packet.extend_from_slice(&[0x00, 0x01]);
        packet.extend_from_slice(&xport.to_be_bytes());
        packet.extend_from_slice(&xip);
        packet.extend_from_slice(&0x0013u16.to_be_bytes());
        packet.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        packet.extend_from_slice(payload);
        packet.resize(20 + 12 + 4 + padded, 0);
        packet
    }

    /// CHANNEL-BIND request, method 0x009 class request, encoded as 0x0009.
    fn is_channel_bind(packet: &[u8]) -> bool {
        packet.len() >= 20
            && packet[0..2] == [0x00, 0x09]
            && packet[4..8] == [0x21, 0x12, 0xa4, 0x42]
    }

    /// XOR-PEER-ADDRESS from a Data indication (method 0x007 class indication).
    fn indication_peer(packet: &[u8]) -> Option<SocketAddr> {
        if packet.len() < 20
            || packet[0..2] != [0x00, 0x17]
            || packet[4..8] != [0x21, 0x12, 0xa4, 0x42]
        {
            return None;
        }
        let length = u16::from_be_bytes([packet[2], packet[3]]) as usize;
        let mut attributes = packet.get(20..20 + length)?;
        while attributes.len() >= 4 {
            let kind = u16::from_be_bytes([attributes[0], attributes[1]]);
            let size = u16::from_be_bytes([attributes[2], attributes[3]]) as usize;
            let padded = size.checked_add(3)? & !3;
            if attributes.len() < 4 + padded {
                return None;
            }
            if kind == 0x0012 && size == 8 && attributes[5] == 0x01 {
                let port = u16::from_be_bytes([attributes[6], attributes[7]]) ^ 0x2112;
                let mut ip = [0u8; 4];
                ip.copy_from_slice(&attributes[8..12]);
                for (byte, mask) in ip.iter_mut().zip([0x21, 0x12, 0xa4, 0x42]) {
                    *byte ^= mask;
                }
                return Some(SocketAddr::new(
                    IpAddr::V4(Ipv4Addr::new(ip[0], ip[1], ip[2], ip[3])),
                    port,
                ));
            }
            attributes = &attributes[4 + padded..];
        }
        None
    }

    fn indication_peers(packets: &[Vec<u8>]) -> Vec<SocketAddr> {
        packets
            .iter()
            .filter_map(|packet| indication_peer(packet))
            .collect()
    }

    fn channel_payloads(packets: &[Vec<u8>]) -> Vec<Vec<u8>> {
        packets
            .iter()
            .filter_map(|packet| {
                if !turn::proto::chandata::ChannelData::is_channel_data(packet) {
                    return None;
                }
                let mut decoded = turn::proto::chandata::ChannelData {
                    raw: packet.clone(),
                    ..Default::default()
                };
                decoded.decode().ok()?;
                Some(decoded.data)
            })
            .collect()
    }

    fn describe(packets: &[Vec<u8>]) -> String {
        packets
            .iter()
            .map(|packet| {
                if let Some(addr) = indication_peer(packet) {
                    format!("data@{addr}")
                } else if turn::proto::chandata::ChannelData::is_channel_data(packet) {
                    format!("channel:{}", packet.len())
                } else if packet.len() >= 2 {
                    format!("stun:{:04x}", u16::from_be_bytes([packet[0], packet[1]]))
                } else {
                    format!("short:{}", packet.len())
                }
            })
            .collect::<Vec<_>>()
            .join(",")
    }

    async fn recv_payload(conn: &impl Conn, payload: &[u8], from: SocketAddr) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        let mut buf = [0u8; 64];
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(
                !remaining.is_zero(),
                "timed out waiting for {payload:?} from {from}"
            );
            let (size, addr) = tokio::time::timeout(remaining, conn.recv_from(&mut buf))
                .await
                .expect("relayed data")
                .unwrap();
            if &buf[..size] == payload {
                assert_eq!(addr, from);
                return;
            }
        }
    }

    async fn try_recv(conn: &impl Conn) -> Option<(Vec<u8>, SocketAddr)> {
        let mut buf = [0u8; 64];
        let Ok(Ok((size, addr))) =
            tokio::time::timeout(Duration::from_millis(50), conn.recv_from(&mut buf)).await
        else {
            return None;
        };
        Some((buf[..size].to_vec(), addr))
    }

    async fn client(secret: &[u8], username: &str, port: u16) -> Client {
        let socket = Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap());
        let client = Client::new(ClientConfig {
            stun_serv_addr: format!("127.0.0.1:{port}"),
            turn_serv_addr: format!("127.0.0.1:{port}"),
            username: username.into(),
            password: credential(secret, username),
            realm: String::new(),
            software: String::new(),
            rto_in_ms: 100,
            conn: socket,
            vnet: None,
        })
        .await
        .unwrap();
        client.listen().await.unwrap();
        client
    }
}
