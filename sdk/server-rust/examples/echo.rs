//! Two-seat contract fixture. Real games keep their rules behind the same callbacks.
use infuser_server::*;
use std::collections::BTreeMap;

#[derive(Default)]
struct Echo {
    table: String,
    seats: BTreeMap<String, Option<Sender>>,
}

impl Echo {
    fn descriptor(&self) -> Session {
        Session {
            id: self.table.clone(),
            activity: Activity::Multiplayer,
            label: "Echo".into(),
            joinable: self.seats.len() < 2,
            max_players: 2,
        }
    }
}
impl Game for Echo {
    fn reserve(&mut self, seat: &Seat, request: &Request) -> Result<Session, Denial> {
        if self.seats.is_empty() {
            if request.target.is_some() {
                return Err(Denial::SessionEnded);
            }
            self.table = session_id();
        } else if request
            .target
            .as_ref()
            .is_none_or(|t| t.session_id != self.table)
        {
            return Err(Denial::SessionExists);
        }
        let descriptor = self.descriptor();
        if !descriptor.joinable {
            return Err(Denial::SessionFull);
        }
        self.seats.insert(seat.id.clone(), None);
        Ok(descriptor)
    }
    fn attach(&mut self, seat: &Seat, output: Sender, _resumed: bool) -> Result<(), Denial> {
        self.seats.insert(seat.id.clone(), Some(output));
        Ok(())
    }
    fn message(&mut self, seat: &Seat, frame: Frame) {
        if frame == Frame::Text("retire".into()) {
            self.table.clear();
            return;
        }
        if let Some(output) = &self.seats[&seat.id] {
            if frame == Frame::Text("round".into()) {
                let player = output.clone();
                tokio::spawn(async move {
                    assert!(
                        player
                            .report_result(&["win"], &[("points", 42)])
                            .await
                            .unwrap()
                    );
                });
                return;
            }
            let _ = output.send(frame);
        }
    }
    fn suspend(&mut self, seat: &Seat) {
        self.seats.insert(seat.id.clone(), None);
    }
    fn release(&mut self, seat: &Seat, _reason: Release) {
        self.seats.remove(&seat.id);
    }
    fn discovery(&self, _room: &Session) -> Option<Discovery> {
        Some(Discovery {
            format: "echo".into(),
            revision: 1,
            match_type: "friendly".into(),
            clock_seconds: 0,
        })
    }
    fn sessions(&self) -> Vec<Session> {
        if self.table.is_empty() || self.seats.is_empty() {
            vec![]
        } else {
            vec![self.descriptor()]
        }
    }
}
fn main() -> anyhow::Result<()> {
    run(Echo::default())
}
