// Modified by Infuser. See INFUSER-CHANGES.md at the root of this crate.

#[cfg(test)]
mod server_test;

pub mod config;
mod integrity;
pub mod request;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};

use config::*;
use request::*;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::{self};
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio::time::{Duration, Instant};
use util::Conn;

use crate::allocation::allocation_manager::*;
use crate::allocation::five_tuple::FiveTuple;
use crate::allocation::reservation::Reservations;
use crate::allocation::AllocationInfo;
use crate::auth::AuthHandler;
use crate::error::*;
use crate::proto::lifetime::DEFAULT_LIFETIME;

const INBOUND_MTU: usize = crate::proto::UDP_RECEIVE_BUFFER_SIZE;

static NONCE_KEY: OnceLock<Vec<u8>> = OnceLock::new();
static PEER_FILTER: OnceLock<fn(SocketAddr) -> bool> = OnceLock::new();
#[allow(clippy::type_complexity)]
static RELAY_HOOK: OnceLock<fn(&(dyn Conn + Send + Sync), &[u8], SocketAddr, bool) -> bool> =
    OnceLock::new();

/// Sets the nonce key once. An empty key is rejected. Repeating the same key
/// is fine; a different key is not.
pub fn set_nonce_key(key: &[u8]) -> Result<()> {
    if key.is_empty() {
        return Err(Error::Other("TURN nonce key is empty".into()));
    }
    match NONCE_KEY.set(key.to_vec()) {
        Ok(()) => Ok(()),
        Err(rejected) => {
            if NONCE_KEY.get().map(Vec::as_slice) == Some(rejected.as_slice()) {
                Ok(())
            } else {
                Err(Error::Other("TURN nonce key is already set".into()))
            }
        }
    }
}

/// Keeps the process key if one is already installed. Callers that arrive
/// together also succeed; the key that landed first stays.
pub fn ensure_nonce_key(key: &[u8]) -> Result<()> {
    match set_nonce_key(key) {
        Ok(()) => Ok(()),
        Err(_) if NONCE_KEY.get().is_some() => Ok(()),
        Err(error) => Err(error),
    }
}

pub(crate) fn nonce_key() -> Result<&'static [u8]> {
    NONCE_KEY
        .get()
        .map(Vec::as_slice)
        .ok_or_else(|| Error::Other("TURN nonce key was not set".into()))
}

/// `forward` is true after a permission or channel binding accepts the peer.
pub fn set_relay_hook(hook: fn(&(dyn Conn + Send + Sync), &[u8], SocketAddr, bool) -> bool) {
    let _ = RELAY_HOOK.set(hook);
}

pub(crate) fn relay_account(
    conn: &(dyn Conn + Send + Sync),
    packet: &[u8],
    src: SocketAddr,
    forward: bool,
) -> bool {
    match RELAY_HOOK.get() {
        Some(hook) => hook(conn, packet, src, forward),
        None => forward,
    }
}

/// When this returns true, CreatePermission, ChannelBind and Send are forbidden.
pub fn set_peer_filter(filter: fn(SocketAddr) -> bool) {
    let _ = PEER_FILTER.set(filter);
}

pub(crate) fn peer_is_denied(addr: SocketAddr) -> bool {
    PEER_FILTER.get().is_some_and(|filter| filter(addr))
}

/// Server is an instance of the TURN Server
pub struct Server {
    auth_handler: Arc<dyn AuthHandler + Send + Sync>,
    realm: String,
    channel_bind_timeout: Duration,
    pub(crate) nonces: Arc<Mutex<HashMap<String, Instant>>>,
    command_tx: Mutex<Option<broadcast::Sender<Command>>>,
    reservations: Arc<Reservations>,
}

impl Server {
    /// creates a new TURN server
    pub async fn new(config: ServerConfig) -> Result<Self> {
        config.validate()?;
        nonce_key()?;

        let (command_tx, _) = broadcast::channel(16);
        let mut s = Server {
            auth_handler: config.auth_handler,
            realm: if config.realm.is_empty() {
                config.realm
            } else {
                crate::auth::prepare_realm(&config.realm)?
            },
            channel_bind_timeout: config.channel_bind_timeout,
            nonces: Arc::new(Mutex::new(HashMap::new())),
            command_tx: Mutex::new(Some(command_tx.clone())),
            reservations: Arc::new(Reservations::default()),
        };

        if s.channel_bind_timeout == Duration::from_secs(0) {
            s.channel_bind_timeout = DEFAULT_LIFETIME;
        }

        for p in config.conn_configs.into_iter() {
            let nonces = Arc::clone(&s.nonces);
            let auth_handler = Arc::clone(&s.auth_handler);
            let realm = s.realm.clone();
            let channel_bind_timeout = s.channel_bind_timeout;
            let handle_rx = command_tx.subscribe();
            let conn = p.conn;
            let allocation_manager = Arc::new(Manager::with_reservations(
                ManagerConfig {
                    relay_addr_generator: p.relay_addr_generator,
                    alloc_close_notify: config.alloc_close_notify.clone(),
                },
                Arc::clone(&s.reservations),
            ));

            tokio::spawn(Server::read_loop(
                conn,
                allocation_manager,
                nonces,
                auth_handler,
                realm,
                channel_bind_timeout,
                handle_rx,
            ));
        }

        Ok(s)
    }

    /// Deletes all existing [`Allocation`][`Allocation`]s by the provided `username`.
    ///
    /// [`Allocation`]: crate::allocation::Allocation
    pub async fn delete_allocations_by_username(&self, username: String) -> Result<()> {
        let tx = {
            let command_tx = self.command_tx.lock().await;
            command_tx.clone().ok_or(Error::ErrClosed)?
        };

        let (closed_tx, closed_rx) = mpsc::channel(1);
        tx.send(Command::DeleteAllocations(username, Arc::new(closed_rx)))
            .map_err(|_| Error::ErrClosed)?;

        closed_tx.closed().await;

        Ok(())
    }

    /// Get information of [`Allocation`][`Allocation`]s by specified [`FiveTuple`]s.
    ///
    /// If `five_tuples` is:
    /// - [`None`]: It returns information about the all
    ///   [`Allocation`][`Allocation`]s.
    /// - [`Some`] and not empty: It returns information about
    ///   the [`Allocation`][`Allocation`]s associated with
    ///   the specified [`FiveTuples`].
    /// - [`Some`], but empty: It returns an empty [`HashMap`].
    ///
    /// [`Allocation`]: crate::allocation::Allocation
    pub async fn get_allocations_info(
        &self,
        five_tuples: Option<Vec<FiveTuple>>,
    ) -> Result<HashMap<FiveTuple, AllocationInfo>> {
        if let Some(five_tuples) = &five_tuples {
            if five_tuples.is_empty() {
                return Ok(HashMap::new());
            }
        }

        let tx = {
            let command_tx = self.command_tx.lock().await;
            command_tx.clone().ok_or(Error::ErrClosed)?
        };

        let (infos_tx, mut infos_rx) = mpsc::channel(1);
        tx.send(Command::GetAllocationsInfo(five_tuples, infos_tx))
            .map_err(|_| Error::ErrClosed)?;

        let mut info: HashMap<FiveTuple, AllocationInfo> = HashMap::new();

        for _ in 0..tx.receiver_count() {
            info.extend(infos_rx.recv().await.ok_or(Error::ErrClosed)?);
        }

        Ok(info)
    }

    async fn read_loop(
        conn: Arc<dyn Conn + Send + Sync>,
        allocation_manager: Arc<Manager>,
        nonces: Arc<Mutex<HashMap<String, Instant>>>,
        auth_handler: Arc<dyn AuthHandler + Send + Sync>,
        realm: String,
        channel_bind_timeout: Duration,
        mut handle_rx: broadcast::Receiver<Command>,
    ) {
        let mut buf = vec![0u8; INBOUND_MTU];

        let (mut close_tx, mut close_rx) = oneshot::channel::<()>();

        let command_task = tokio::spawn({
            let allocation_manager = Arc::clone(&allocation_manager);

            async move {
                loop {
                    match handle_rx.recv().await {
                        Ok(Command::DeleteAllocations(name, completion)) => {
                            allocation_manager
                                .delete_allocations_by_username(name.as_str())
                                .await;
                            drop(completion);
                            continue;
                        }
                        Ok(Command::DeleteFrom(src, completion)) => {
                            allocation_manager.delete_allocations_from(src).await;
                            drop(completion);
                            continue;
                        }
                        Ok(Command::DeletePeer(peer, completion)) => {
                            allocation_manager
                                .delete_allocations_by_peer(peer.as_str())
                                .await;
                            drop(completion);
                            continue;
                        }
                        Ok(Command::GetAllocationsInfo(five_tuples, tx)) => {
                            let infos = allocation_manager.get_allocations_info(five_tuples).await;
                            let _ = tx.send(infos).await;

                            continue;
                        }
                        Ok(Command::Close(completion)) => {
                            close_rx.close();
                            // Keep the close acknowledgement in the JoinHandle
                            // until the read loop has released its sockets.
                            break Some(completion);
                        }
                        Err(RecvError::Closed) => {
                            close_rx.close();
                            break None;
                        }
                        Err(RecvError::Lagged(n)) => {
                            log::warn!("Turn server has lagged by {n} messages");
                            continue;
                        }
                    }
                }
            }
        });

        loop {
            let (n, addr) = tokio::select! {
                v = conn.recv_from(&mut buf) => {
                    match v {
                        Ok(v) => v,
                        Err(err) => {
                            log::debug!("exit read loop on error: {err}");
                            break;
                        }
                    }
                },
                _ = close_tx.closed() => break
            };

            let mut r = Request {
                conn: Arc::clone(&conn),
                src_addr: addr,
                buff: buf[..n].to_vec(),
                allocation_manager: Arc::clone(&allocation_manager),
                nonces: Arc::clone(&nonces),
                auth_handler: Arc::clone(&auth_handler),
                realm: realm.clone(),
                channel_bind_timeout,
            };

            if let Err(err) = r.handle_request().await {
                log::error!("error when handling datagram: {err}");
            }
        }

        let _ = allocation_manager.close().await;
        let _ = conn.close().await;
        command_task.abort();
        let _ = command_task.await;
    }

    /// Drops allocations whose REST username is `{expires}:{peer}`.
    pub async fn delete_allocations_by_peer(&self, peer: &str) -> Result<()> {
        let tx = {
            let command_tx = self.command_tx.lock().await;
            command_tx.clone().ok_or(Error::ErrClosed)?
        };
        let (closed_tx, closed_rx) = mpsc::channel(1);
        tx.send(Command::DeletePeer(peer.to_owned(), Arc::new(closed_rx)))
            .map_err(|_| Error::ErrClosed)?;
        closed_tx.closed().await;
        Ok(())
    }

    /// Drops allocations whose client address is `src` (a closed TCP control connection).
    pub async fn delete_allocations_from(&self, src: SocketAddr) -> Result<()> {
        let tx = {
            let command_tx = self.command_tx.lock().await;
            command_tx.clone().ok_or(Error::ErrClosed)?
        };
        let (closed_tx, closed_rx) = mpsc::channel(1);
        tx.send(Command::DeleteFrom(src, Arc::new(closed_rx)))
            .map_err(|_| Error::ErrClosed)?;
        closed_tx.closed().await;
        Ok(())
    }

    /// Close stops the TURN Server. It cleans up any associated state and closes all connections it is managing.
    pub async fn close(&self) -> Result<()> {
        let tx = {
            let mut command_tx = self.command_tx.lock().await;
            command_tx.take()
        };

        if let Some(tx) = tx {
            if tx.receiver_count() == 0 {
                self.reservations.clear().await;
                return Ok(());
            }

            let (closed_tx, closed_rx) = mpsc::channel(1);
            let _ = tx.send(Command::Close(Arc::new(closed_rx)));
            closed_tx.closed().await
        }

        self.reservations.clear().await;
        Ok(())
    }
}

/// The protocol to communicate between the [`Server`]'s public methods
/// and the tasks spawned in the [`Server::read_loop`] method.
#[derive(Clone)]
enum Command {
    /// Command to delete [`Allocation`][`Allocation`] by provided `username`.
    ///
    /// [`Allocation`]: `crate::allocation::Allocation`
    DeleteAllocations(String, Arc<mpsc::Receiver<()>>),
    DeleteFrom(SocketAddr, Arc<mpsc::Receiver<()>>),
    DeletePeer(String, Arc<mpsc::Receiver<()>>),

    /// Command to get information of [`Allocation`][`Allocation`]s by provided [`FiveTuple`]s.
    ///
    /// [`Allocation`]: `crate::allocation::Allocation`
    GetAllocationsInfo(
        Option<Vec<FiveTuple>>,
        mpsc::Sender<HashMap<FiveTuple, AllocationInfo>>,
    ),

    /// Command to close the [`Server`].
    Close(Arc<mpsc::Receiver<()>>),
}
