//! Server-side adapter for Infuser's managed WebSocket sessions (v1).
//! Implement [Game] with short synchronous callbacks and pass it to [run].
//! The adapter serializes game mutations, including final-seat reservations.
mod api;
mod host;
mod proof;
mod transport;

use serde::{Deserialize, Serialize};
use std::time::Instant;
use tokio::sync::mpsc;
pub use transport::run;

/// A fresh public room ID. Never reuse an ID, including on rematch.
pub fn session_id() -> String {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut id = [0; 16];
    SystemRandom::new()
        .fill(&mut id)
        .expect("system entropy unavailable");
    format!("{:032x}", u128::from_be_bytes(id))
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Activity {
    Solo,
    Multiplayer,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Play,
    Create,
    Join,
    Resume,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Target {
    pub session_id: String,
    pub player_id: Option<String>,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    pub action: Action,
    pub activity: Option<Activity>,
    pub target: Option<Target>,
}

/// Verified by Infuser. Keep this identity on the server.
#[derive(Debug, Clone, Deserialize)]
pub struct Player {
    pub player_id: String,
    pub name: String,
    /// Display-only preset ID. Guests and older hosts have no portrait.
    pub avatar: Option<String>,
    pub guest: bool,
    pub launch_id: String,
}

/// The same seat survives a successful reconnect. Use its ID as a private key.
#[derive(Debug, Clone)]
pub struct Seat {
    pub id: String,
    pub player: Player,
}

/// Optional public multiplayer settings. Use short lowercase identifiers.
/// A zero clock means untimed. Never include private state in these fields.
#[derive(Debug, Clone, Serialize)]
pub struct Discovery {
    pub format: String,
    pub revision: u32,
    pub match_type: String,
    pub clock_seconds: u32,
}

/// Public room descriptor. Use only public information in the label.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    pub label: String,
    pub activity: Activity,
    pub joinable: bool,
    pub max_players: u32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Denial {
    SessionEnded,
    SessionFull,
    FriendLeft,
    SessionUnavailable,
    ServerDraining,
    CapacityUnavailable,
    ResumeExpired,
    AlreadyConnected,
    AdmissionRejected,
    SessionExists,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    Running,
    Draining,
    Stopping,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Release {
    Left,
    Expired,
    Ended,
    Cancelled,
    Stopping,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Text(String),
    Binary(Vec<u8>),
}

/// Bounded per-connection queue. Replace the old sender on every attach.
#[derive(Clone)]
pub struct Sender {
    results: Option<api::Reporter>,
    tx: mpsc::Sender<Frame>,
    limit: usize,
}
impl Sender {
    /// Commit declared achievements and personal bests for this admitted player.
    /// Returns false for guests and hosts without records. Safe to repeat.
    pub async fn report_result(
        &self,
        achievements: &[&str],
        bests: &[(&str, i64)],
    ) -> anyhow::Result<bool> {
        let Some(reporter) = &self.results else {
            return Ok(false);
        };
        let bests = bests
            .iter()
            .copied()
            .collect::<std::collections::BTreeMap<_, _>>();
        reporter
            .put(serde_json::json!({"achievements":achievements,"bests":bests}))
            .await
    }

    /// Returns the unsent frame if oversized, disconnected or backpressured.
    pub fn send(&self, frame: Frame) -> Result<(), Frame> {
        if frame.len() > self.limit {
            return Err(frame);
        }
        self.tx.try_send(frame).map_err(|e| e.into_inner())
    }
}
impl Frame {
    fn len(&self) -> usize {
        match self {
            Self::Text(v) => v.len(),
            Self::Binary(v) => v.len(),
        }
    }
}

/// No blocking I/O or long computations in callbacks. Advance game clocks
/// from absolute deadlines. A reservation is private until attach succeeds.
pub trait Game: Send + 'static {
    /// Reserve atomically or reject without changing state. Return a joinable
    /// descriptor for a successful final join. Close the room in attach.
    fn reserve(&mut self, seat: &Seat, request: &Request) -> Result<Session, Denial>;
    /// Send a fresh private view. Failure releases this seat.
    fn attach(&mut self, seat: &Seat, output: Sender, resumed: bool) -> Result<(), Denial>;
    fn message(&mut self, seat: &Seat, frame: Frame);
    /// Return all rooms, including pending and disconnected seats. Omitting
    /// a room retires it and releases every remaining seat.
    fn sessions(&self) -> Vec<Session>;
    /// Called only for multiplayer on coordinators supporting discovery v1.
    /// Keep validating compatibility in the private game handshake.
    fn discovery(&self, _room: &Session) -> Option<Discovery> {
        None
    }
    fn suspend(&mut self, _seat: &Seat) {}
    /// Return false when a disconnected seat has forfeited or its clock ran out.
    fn can_resume(&self, _seat: &Seat) -> bool {
        true
    }
    fn release(&mut self, seat: &Seat, reason: Release);
    fn control(&mut self, _state: Control) {}
    fn tick(&mut self, _now: Instant) {}
}
