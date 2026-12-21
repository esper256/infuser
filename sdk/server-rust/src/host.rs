use super::*;
use crate::{
    api::Api,
    proof::Proof,
    transport::{Event, Upgrade},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};
use tokio::{
    sync::{mpsc, oneshot},
    task::AbortHandle,
};

struct Live {
    id: String,
    task: AbortHandle,
}
impl Drop for Live {
    fn drop(&mut self) {
        self.task.abort();
    }
}
struct Entry {
    seat: Seat,
    room: String,
    active: Option<Live>,
    pending: Option<(String, Instant)>,
    expires: Option<Instant>,
    until: u64,
}
impl Entry {
    // Confirmation already updated the host directory before HTTP upgrade.
    // Do not erase that handle on a snapshot racing the upgrade callback.
    fn reported(&self) -> Option<&str> {
        self.pending
            .as_ref()
            .map(|(id, _)| id.as_str())
            .or_else(|| self.active())
    }
    fn active(&self) -> Option<&str> {
        self.active.as_ref().map(|l| l.id.as_str())
    }
}

pub(crate) struct Host<G: Game> {
    game: G,
    api: Api,
    seats: BTreeMap<String, Entry>,
    last_report: Option<(Vec<Value>, Value)>,
    last_control: Option<Control>,
}
impl<G: Game> Host<G> {
    pub fn new(game: G, api: Api) -> Self {
        Self {
            game,
            api,
            seats: BTreeMap::new(),
            last_report: None,
            last_control: None,
        }
    }
    fn release(&mut self, id: &str, reason: Release) {
        if let Some(entry) = self.seats.remove(id) {
            self.game.release(&entry.seat, reason);
        }
    }
    pub fn retired(&self) -> bool {
        self.api.retired
    }
    pub fn stop(&mut self) {
        for (_, e) in std::mem::take(&mut self.seats) {
            self.game.release(&e.seat, Release::Stopping);
        }
    }
    pub fn tick(&mut self) {
        let now = Instant::now();
        self.game.tick(now);
        let mut expired = Vec::new();
        for (id, e) in &mut self.seats {
            if e.expires
                .is_some_and(|end| end <= now || !self.game.can_resume(&e.seat))
            {
                expired.push((id.clone(), Release::Expired));
            } else if e.pending.as_ref().is_some_and(|(_, end)| *end <= now) {
                e.pending = None;
                if e.active.is_none() && e.expires.is_none() {
                    expired.push((id.clone(), Release::Cancelled));
                }
            }
        }
        for (id, why) in expired {
            self.release(&id, why);
        }
    }
    fn descriptor(&self, room: &Session) -> Value {
        let mut value = json!(room);
        if room.activity == Activity::Multiplayer
            && self
                .api
                .registration()
                .is_ok_and(|r| r.limits.discovery_versions.contains(&1))
            && let Some(details) = self.game.discovery(room)
        {
            let mut details = json!(details);
            details["version"] = json!(1);
            value["discovery"] = details;
        }
        value
    }
    pub async fn sync(&mut self, control: bool) -> anyhow::Result<()> {
        if control {
            let state = self.api.control().await?;
            if self.last_control != Some(state) {
                self.last_control = Some(state);
                self.game.control(state);
            }
            if state == Control::Stopping {
                self.stop();
            }
        }
        let sessions = self.game.sessions();
        let ended: Vec<_> = self
            .seats
            .iter()
            .filter(|(_, e)| !sessions.iter().any(|r| r.id == e.room))
            .map(|(id, _)| id.clone())
            .collect();
        for id in ended {
            self.release(&id, Release::Ended);
        }
        let mut rooms = Vec::new();
        for room in sessions {
            let mut value = self.descriptor(&room);
            value["connections"] = json!(
                self.seats
                    .values()
                    .filter(|e| e.room == room.id)
                    .filter_map(Entry::reported)
                    .collect::<Vec<_>>()
            );
            rooms.push(value);
        }
        let seats = json!(
            self.seats
                .iter()
                .filter(|(_, e)| !e.seat.player.guest)
                .map(|(id, e)| (id, e.until))
                .collect::<BTreeMap<_, _>>()
        );
        let report = (rooms, seats);
        if control || self.last_report.as_ref() != Some(&report) {
            for id in self.api.report(&report.0, &report.1).await? {
                if self
                    .seats
                    .get(&id)
                    .is_some_and(|e| e.until > 0 && e.pending.is_none())
                {
                    self.release(&id, Release::Expired);
                }
            }
            self.last_report = Some(report);
        }
        Ok(())
    }

    fn reserve(&mut self, p: &Proof) -> Result<(String, Session), Denial> {
        let mut request = p.request.clone();
        let rooms = self.game.sessions();
        if request.action == Action::Resume {
            let target = request.target.ok_or(Denial::ResumeExpired)?;
            let entry = self
                .seats
                .values()
                .find(|e| {
                    e.room == target.session_id
                        && match &p.seat_id {
                            Some(id) => {
                                e.seat.id == *id
                                    && e.active.is_none()
                                    && e.expires.is_some()
                                    && e.until > api::now()
                                    && self.game.can_resume(&e.seat)
                            }
                            None => e.seat.player.launch_id == p.player.launch_id,
                        }
                        && e.seat.player.player_id == p.player.player_id
                        && e.seat.player.guest == p.player.guest
                        && e.expires.is_none_or(|end| end > Instant::now())
                })
                .ok_or(Denial::ResumeExpired)?;
            if entry.pending.is_some() {
                return Err(Denial::AlreadyConnected);
            }
            let room = rooms
                .into_iter()
                .find(|r| r.id == target.session_id)
                .ok_or(Denial::SessionEnded)?;
            return Ok((entry.seat.id.clone(), room));
        }
        if self.api.state != Control::Running {
            return Err(Denial::ServerDraining);
        }
        if request.action == Action::Play
            && request.activity == Some(Activity::Multiplayer)
            && rooms.iter().any(|r| r.activity == Activity::Multiplayer)
        {
            let room = rooms
                .iter()
                .find(|r| r.activity == Activity::Multiplayer && r.joinable)
                .ok_or(Denial::SessionUnavailable)?;
            request.action = Action::Join;
            request.target = Some(Target {
                session_id: room.id.clone(),
                player_id: None,
            });
        }
        if request.action == Action::Join {
            let target = request.target.as_ref().ok_or(Denial::SessionEnded)?;
            let room = rooms
                .iter()
                .find(|r| r.id == target.session_id)
                .ok_or(Denial::SessionEnded)?;
            if let Some(friend) = &target.player_id
                && !self.seats.values().any(|e| {
                    e.room == room.id && e.active.is_some() && e.seat.player.player_id == *friend
                })
            {
                return Err(Denial::FriendLeft);
            }
            if !room.joinable {
                return Err(Denial::SessionUnavailable);
            }
        }
        let seat = Seat {
            id: p.seat_id.clone().unwrap_or_else(session_id),
            player: p.player.clone(),
        };
        let room = self.game.reserve(&seat, &request)?;
        let invalid = if request
            .target
            .as_ref()
            .is_some_and(|t| t.session_id != room.id)
        {
            Some(Denial::SessionEnded)
        } else if self
            .seats
            .values()
            .any(|e| e.room == room.id && e.seat.player.launch_id == p.player.launch_id)
        {
            Some(Denial::AlreadyConnected)
        } else if self.seats.values().filter(|e| e.room == room.id).count()
            >= room.max_players as usize
        {
            Some(Denial::SessionFull)
        } else {
            None
        };
        if let Some(reason) = invalid {
            self.game.release(&seat, Release::Cancelled);
            return Err(reason);
        }
        let id = seat.id.clone();
        self.seats.insert(
            id.clone(),
            Entry {
                seat,
                room: room.id.clone(),
                pending: None,
                active: None,
                expires: None,
                until: 0,
            },
        );
        Ok((id, room))
    }

    async fn open(
        &mut self,
        proof: &str,
        path: &str,
        deadline: Instant,
        reply: oneshot::Sender<Upgrade>,
    ) -> anyhow::Result<()> {
        use anyhow::ensure;
        ensure!(deadline > Instant::now() && !reply.is_closed());
        let reg = self.api.registration()?;
        ensure!(reg.connection.path == path);
        let scope = reg.scope.clone();
        let recovery = reg.recovery_seconds;
        let p = self.api.verifier.verify(proof, &scope, api::now())?;
        if recovery > 0 && !p.player.guest {
            ensure!(p.seat_id.as_ref().is_some_and(|id| {
                id.len() == 32
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                    && (p.request.action == Action::Resume || !self.seats.contains_key(id))
            }));
        } else {
            ensure!(p.seat_id.is_none());
        }
        let connection = p.connection_id.clone();
        let (id, session) = match self.reserve(&p) {
            Ok(value) => value,
            Err(error) => {
                let _ = self.api.confirm(&connection, &json!({"error":error})).await;
                return Ok(());
            }
        };
        let resumed = p.request.action == Action::Resume;
        // Even a lost response may have changed the remote directory.
        self.last_report = None;
        let session = self.descriptor(&session);
        let confirmed = tokio::time::timeout_at(
            deadline.into(),
            self.api.confirm(&connection, &json!({"session":session})),
        )
        .await;
        if matches!(confirmed, Ok(Ok(()))) && resumed {
            // A committed resume cancels the old generation at the gateway.
            let e = self.seats.get_mut(&id).unwrap();
            if e.active.take().is_some() {
                e.expires = Some(Instant::now() + Duration::from_secs(30));
                self.game.suspend(&e.seat);
            }
        }
        if matches!(confirmed, Ok(Ok(())))
            && Instant::now() < deadline
            && let Ok(reg) = self.api.registration()
        {
            let limit = reg.connection.max_message_bytes;
            let upgrade = Upgrade {
                player: p.player,
                id: id.clone(),
                connection: connection.clone(),
                resumed,
                limit,
                protocols: reg.connection.protocols.clone(),
            };
            if reply.send(upgrade).is_ok() {
                self.seats.get_mut(&id).unwrap().pending = Some((connection, deadline));
                return Ok(());
            }
        }
        if !resumed {
            self.release(&id, Release::Cancelled);
        }
        Ok(())
    }

    pub async fn handle(&mut self, event: Event, tx: &mpsc::Sender<Event>) {
        match event {
            Event::Open {
                proof,
                path,
                deadline,
                reply,
            } => {
                let _ = self.open(&proof, &path, deadline, reply).await;
            }
            Event::Attach(upgrade, socket) => {
                let Upgrade {
                    player,
                    id,
                    connection,
                    limit,
                    resumed,
                    ..
                } = upgrade;
                let Some(e) = self.seats.get_mut(&id) else {
                    return;
                };
                let now = Instant::now();
                if !e
                    .pending
                    .as_ref()
                    .is_some_and(|(c, end)| c == &connection && *end > now)
                    || e.expires.is_some_and(|end| end <= now)
                {
                    return;
                }
                e.pending = None;
                e.active = None;
                e.expires = None;
                e.until = 0;
                e.seat.player = player;
                let (out, rx) = mpsc::channel((2_097_152 / limit).clamp(2, 64));
                if self
                    .game
                    .attach(
                        &e.seat,
                        Sender {
                            tx: out,
                            limit,
                            results: (!e.seat.player.guest).then(|| self.api.reporter(&connection)),
                        },
                        resumed,
                    )
                    .is_err()
                {
                    self.release(&id, Release::Cancelled);
                    return;
                }
                let task = tokio::spawn(transport::pump(
                    *socket,
                    rx,
                    tx.clone(),
                    id,
                    connection.clone(),
                ));
                e.active = Some(Live {
                    id: connection,
                    task: task.abort_handle(),
                });
            }
            Event::Input {
                id,
                connection,
                frame,
            } => {
                let Some(e) = self
                    .seats
                    .get_mut(&id)
                    .filter(|e| e.active() == Some(&connection))
                else {
                    return;
                };
                match frame {
                    Ok(data) => self.game.message(&e.seat, data),
                    Err(None) => self.release(&id, Release::Left),
                    Err(Some(disconnected)) => {
                        e.active = None;
                        let recovery = self
                            .api
                            .registration()
                            .map(|r| r.recovery_seconds)
                            .unwrap_or(0);
                        let grace = if recovery > 0 && !e.seat.player.guest {
                            recovery
                        } else {
                            30
                        };
                        e.expires = Some(disconnected + Duration::from_secs(grace));
                        e.until =
                            api::now() + grace.saturating_sub(disconnected.elapsed().as_secs());
                        self.game.suspend(&e.seat);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Counter(Vec<(String, Release)>);
    impl Game for Counter {
        fn reserve(&mut self, _: &Seat, _: &Request) -> Result<Session, Denial> {
            unreachable!()
        }
        fn attach(&mut self, _: &Seat, _: Sender, _: bool) -> Result<(), Denial> {
            unreachable!()
        }
        fn message(&mut self, _: &Seat, _: Frame) {
            unreachable!()
        }
        fn sessions(&self) -> Vec<Session> {
            vec![]
        }
        fn release(&mut self, seat: &Seat, why: Release) {
            self.0.push((seat.id.clone(), why));
        }
    }
    fn entry(id: &str) -> Entry {
        Entry {
            seat: Seat {
                id: id.into(),
                player: Player {
                    player_id: "player".into(),
                    launch_id: "launch".into(),
                    avatar: None,
                    guest: false,
                    name: "Sky".into(),
                },
            },
            room: "table".into(),
            active: None,
            pending: Some(("proof".into(), Instant::now())),
            expires: None,
            until: 0,
        }
    }
    #[test]
    fn cancelled_upgrades_and_held_seats_have_single_release_owners() {
        let mut host = Host::new(Counter::default(), api::fixture().0);
        host.seats.insert("new".into(), entry("new"));
        let mut held = entry("held");
        held.expires = Some(Instant::now() + Duration::from_secs(25));
        host.seats.insert("held".into(), held);
        assert_eq!(host.seats["new"].reported(), Some("proof"));
        host.tick();
        assert_eq!(host.seats["held"].reported(), None);
        assert_eq!(host.game.0, vec![("new".into(), Release::Cancelled)]);
        let held = host.seats.get_mut("held").unwrap();
        assert!(held.pending.is_none());
        held.expires = Some(Instant::now());
        host.tick();
        host.stop();
        assert_eq!(
            host.game.0,
            vec![
                ("new".into(), Release::Cancelled),
                ("held".into(), Release::Expired)
            ]
        );
    }
}
