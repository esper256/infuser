//! Sun Vault's complete authoritative server. The adapter owns sockets and
//! session proofs. This file owns the private cards, deadlines and table state.
use infuser_server::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
use sun_vault::{compare, legal};

const FORMAT: &str = "trio";
const REVISION: u32 = 1;
const TURN: u64 = 60;
const SETUP: Duration = Duration::from_secs(20);
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Input {
    Deck {
        format: String,
        catalog: u32,
        seconds: u64,
        cards: [u32; 3],
    },
    Pick {
        game: String,
        decision: String,
        card: u32,
    },
}
struct Side {
    id: String,
    player: Player,
    output: Option<Sender>,
    cards: Vec<u32>,
    choice: Option<u32>,
    score: u8,
    released: bool,
}
impl Side {
    fn new(seat: &Seat) -> Self {
        Self {
            id: seat.id.clone(),
            player: seat.player.clone(),
            output: None,
            cards: vec![],
            choice: None,
            score: 0,
            released: false,
        }
    }
}
#[derive(PartialEq, Eq, Clone, Copy)]
enum Stage {
    Setup,
    Waiting,
    Playing,
    Finished,
    Retired,
}

struct Table {
    room: String,
    game: String,
    decision: String,
    sides: Vec<Side>,
    stage: Stage,
    until: Instant,
    waiting_until: Option<Instant>,
    revealed: Vec<[u32; 2]>,
    result: Option<&'static str>,
}
impl Table {
    fn new(seat: &Seat) -> Self {
        Self {
            room: session_id(),
            game: session_id(),
            decision: session_id(),
            sides: vec![Side::new(seat)],
            stage: Stage::Setup,
            until: Instant::now() + SETUP,
            waiting_until: None,
            revealed: vec![],
            result: None,
        }
    }
    fn descriptor(&self) -> Session {
        Session {
            id: self.room.clone(),
            label: format!("Sun Vault · {}", &self.room[..5]),
            activity: Activity::Multiplayer,
            max_players: 2,
            joinable: self.stage == Stage::Waiting && self.sides[0].output.is_some(),
        }
    }
    fn join(&mut self, seat: &Seat) -> Result<Session, Denial> {
        let allowed = self.descriptor();
        if !allowed.joinable || self.sides.len() != 1 {
            return Err(Denial::SessionFull);
        }
        if self.sides[0].player.player_id == seat.player.player_id {
            return Err(Denial::AlreadyConnected);
        }
        // Confirm against the public descriptor that allowed this join.
        // The internal seat is already taken when the next request arrives.
        self.waiting_until = Some(self.until);
        self.sides.push(Side::new(seat));
        self.stage = Stage::Setup;
        self.until = Instant::now() + SETUP;
        Ok(allowed)
    }
    fn view(&self, index: usize) -> Value {
        let me = &self.sides[index];
        let stage = match self.stage {
            Stage::Setup if me.cards.is_empty() => "deck",
            Stage::Setup | Stage::Waiting => "waiting",
            Stage::Playing if me.choice.is_some() => "locked",
            Stage::Playing => "pick",
            Stage::Finished | Stage::Retired => "finished",
        };
        let history: Vec<_> = self
            .revealed
            .iter()
            .map(|pair| [pair[index], pair[1 - index]])
            .collect();
        json!({"stage":stage,"game":self.game,"decision":self.decision,"hand":me.cards,"history":history,
            // Only the public display fields from the verified seat belong on the wire.
            "rival":self.sides.get(1-index).map(|s|json!({"name":s.player.name,"avatar":s.player.avatar,"player_id":s.player.player_id})),
            "score":me.score,"opponent":self.sides.get(1-index).map(|s|s.score),
            "remaining_ms":self.until.saturating_duration_since(Instant::now()).as_millis(),"result":self.result})
    }
    fn send_views(&self) {
        for (i, side) in self.sides.iter().enumerate() {
            if let Some(output) = &side.output {
                let _ = output.send(Frame::Text(self.view(i).to_string()));
            }
        }
    }
    fn finish(&mut self, reason: &'static str) {
        self.result = Some(reason);
        self.stage = Stage::Finished;
        self.until = Instant::now() + Duration::from_secs(60);
    }
    fn input(&mut self, index: usize, input: Input) -> bool {
        if Instant::now() >= self.until {
            return false;
        }
        let me = &mut self.sides[index];
        match input {
            Input::Deck {
                format,
                catalog,
                seconds,
                cards: [a, b, c],
            } => {
                if self.stage != Stage::Setup
                    || !me.cards.is_empty()
                    || format != FORMAT
                    || catalog != REVISION
                    || seconds != TURN
                    || !legal(a, b, c)
                {
                    return false;
                }
                me.cards = vec![a, b, c];
                if self.sides.len() == 1 {
                    self.stage = Stage::Waiting;
                    self.until = Instant::now() + Duration::from_secs(180);
                } else {
                    self.stage = Stage::Playing;
                    self.until = Instant::now() + Duration::from_secs(TURN);
                }
            }
            Input::Pick {
                game,
                decision,
                card,
            } => {
                if self.stage != Stage::Playing
                    || self.game != game
                    || self.decision != decision
                    || me.choice.is_some()
                    || !me.cards.contains(&card)
                {
                    return false;
                }
                me.choice = Some(card);
                if let (Some(a), Some(b)) = (self.sides[0].choice, self.sides[1].choice) {
                    let result = compare(a, b);
                    for (i, side) in self.sides.iter_mut().enumerate() {
                        side.cards.retain(|c| Some(*c) != side.choice);
                        side.choice = None;
                        if result == [1, -1][i] {
                            side.score += 1;
                        }
                    }
                    self.revealed.push([a, b]);
                    self.decision = session_id();
                    self.until = Instant::now() + Duration::from_secs(TURN);
                    if self.revealed.len() == 3 {
                        self.finish("complete");
                    }
                }
            }
        }
        true
    }
    fn expire(&mut self, now: Instant) {
        if now >= self.until {
            if self.stage == Stage::Finished {
                self.stage = Stage::Retired;
            } else if self.stage != Stage::Retired {
                self.finish("timeout");
                self.send_views();
            }
        }
    }
}

#[derive(Default)]
struct Vault {
    rooms: BTreeMap<String, Table>,
    draining: bool,
}
impl Vault {
    fn find(&mut self, seat: &Seat) -> Option<(&mut Table, usize)> {
        self.rooms.values_mut().find_map(|t| {
            let index = t.sides.iter().position(|s| s.id == seat.id)?;
            Some((t, index))
        })
    }
}
impl Game for Vault {
    fn control(&mut self, state: Control) {
        self.draining = state != Control::Running;
    }
    fn reserve(&mut self, seat: &Seat, request: &Request) -> Result<Session, Denial> {
        if self.draining {
            return Err(Denial::ServerDraining);
        }
        match request.action {
            Action::Join => {
                let target = request.target.as_ref().ok_or(Denial::SessionEnded)?;
                let table = self
                    .rooms
                    .get_mut(&target.session_id)
                    .ok_or(Denial::SessionEnded)?;
                table.expire(Instant::now());
                table.join(seat)
            }
            Action::Create | Action::Play
                if request.activity == Some(Activity::Multiplayer) && request.target.is_none() =>
            {
                if self.rooms.len() >= 32 {
                    return Err(Denial::CapacityUnavailable);
                }
                let table = Table::new(seat);
                let descriptor = table.descriptor();
                self.rooms.insert(table.room.clone(), table);
                Ok(descriptor)
            }
            _ => Err(Denial::AdmissionRejected),
        }
    }
    fn attach(&mut self, seat: &Seat, output: Sender, _resumed: bool) -> Result<(), Denial> {
        let (table, index) = self.find(seat).ok_or(Denial::SessionEnded)?;
        table.expire(Instant::now());
        table.sides[index].output = Some(output);
        table.send_views();
        Ok(())
    }
    fn message(&mut self, seat: &Seat, frame: Frame) {
        let Some((table, index)) = self.find(seat) else {
            return;
        };
        if let Frame::Text(text) = frame
            && text.len() <= 512
            && let Ok(cmd) = serde_json::from_str(&text)
            && table.input(index, cmd)
        {
            table.send_views();
        }
    }
    fn discovery(&self, _room: &Session) -> Option<Discovery> {
        Some(Discovery {
            format: FORMAT.into(),
            revision: REVISION,
            match_type: "duel".into(),
            clock_seconds: TURN as u32,
        })
    }
    fn sessions(&self) -> Vec<Session> {
        self.rooms
            .values()
            .filter(|t| t.stage != Stage::Retired)
            .map(Table::descriptor)
            .collect()
    }
    fn can_resume(&self, seat: &Seat) -> bool {
        self.rooms.values().any(|t| {
            !matches!(t.stage, Stage::Finished | Stage::Retired)
                && t.until > Instant::now()
                && t.sides.iter().any(|s| s.id == seat.id && !s.released)
        })
    }
    fn suspend(&mut self, seat: &Seat) {
        if let Some((t, i)) = self.find(seat) {
            t.sides[i].output = None;
        }
    }
    fn release(&mut self, seat: &Seat, reason: Release) {
        if let Some((t, i)) = self.find(seat) {
            if reason == Release::Cancelled && i == 1 && t.stage == Stage::Setup {
                t.sides.pop();
                t.stage = Stage::Waiting;
                t.until = t.waiting_until.take().unwrap_or(t.until);
                t.expire(Instant::now());
                t.send_views();
                return;
            }
            t.sides[i].output = None;
            t.sides[i].released = true;
            if t.stage != Stage::Finished {
                t.finish("left");
                t.send_views();
            }
            if t.sides.iter().all(|side| side.released) {
                let room = t.room.clone();
                self.rooms.remove(&room);
            }
        }
    }
    fn tick(&mut self, now: Instant) {
        for table in self.rooms.values_mut() {
            table.expire(now);
        }
        self.rooms.retain(|_, t| t.stage != Stage::Retired);
    }
}
fn main() -> anyhow::Result<()> {
    run(Vault::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn seat(no: &str) -> Seat {
        Seat {
            id: format!("seat-{no}"),
            player: Player {
                player_id: no.into(),
                name: no.into(),
                launch_id: format!("launch-{no}"),
                avatar: None,
                guest: false,
            },
        }
    }
    fn deck(cards: [u32; 3]) -> Input {
        Input::Deck {
            format: "trio".into(),
            catalog: 1,
            seconds: TURN,
            cards,
        }
    }
    fn picking() -> Table {
        let mut table = Table::new(&seat("a"));
        assert!(!table.descriptor().joinable);
        assert!(table.input(0, deck([1, 3, 5])));
        assert!(!table.input(0, deck([2, 3, 4])));
        let mut second = Side::new(&seat("b"));
        second.cards = vec![2, 3, 4];
        table.sides.push(second);
        table.stage = Stage::Playing;
        table
    }
    fn pick(t: &Table, card: u32) -> Input {
        Input::Pick {
            game: t.game.clone(),
            decision: t.decision.clone(),
            card,
        }
    }
    #[test]
    fn only_public_rival_fields_reach_the_table() {
        let mut t = picking();
        t.sides[0].player.avatar = Some("loot-raccoon".into());
        assert_eq!(
            t.view(1)["rival"],
            json!({"player_id":"a","name":"a","avatar":"loot-raccoon"})
        );
        assert_eq!(t.view(0)["rival"]["avatar"], Value::Null);
    }
    #[test]
    fn decisions_are_private_and_single_use() {
        let mut t = picking();
        let before = t.view(1);
        let stale = pick(&t, 3);
        assert!(!t.input(0, pick(&t, 4)));
        assert!(t.input(0, pick(&t, 5)));
        assert!(!t.input(0, pick(&t, 3)));
        let mut after = t.view(1);
        after["remaining_ms"] = before["remaining_ms"].clone();
        assert_eq!(after, before);
        assert_eq!(after["hand"], json!([2, 3, 4]));
        assert!(t.input(1, pick(&t, 4)));
        assert!(!t.input(0, stale));
        assert_eq!(t.view(1)["history"], json!([[4, 5]]));
        let mut new = picking();
        assert!(!new.input(0, pick(&t, 3)));
        assert_ne!(t.game, new.game);
        assert_ne!(t.room, new.room);
    }
    #[test]
    fn invalid_decks_stay_closed_and_setup_and_play_have_deadlines() {
        let mut t = Table::new(&seat("a"));
        for cards in [[0, 3, 6], [3, 3, 3], [3, 4, 5], [u32::MAX, 2, 3]] {
            assert!(!t.input(0, deck(cards)));
        }
        assert!(!t.input(
            0,
            Input::Deck {
                format: "trio".into(),
                seconds: TURN,
                catalog: 2,
                cards: [1, 3, 5]
            }
        ));
        assert!(!t.descriptor().joinable);
        for mut table in [t, picking()] {
            table.expire(table.until);
            assert_eq!(table.view(0)["result"], "timeout");
            assert!(!table.input(0, pick(&table, 3)));
            table.expire(table.until);
            assert!(table.stage == Stage::Retired);
        }
    }

    #[test]
    fn offline_turn_expiry_releases_both_seats_before_the_results_screen_expires() {
        let mut game = Vault::default();
        let table = picking();
        let end = table.until;
        game.rooms.insert(table.room.clone(), table);
        for id in ["a", "b"] {
            game.suspend(&seat(id));
            assert!(game.can_resume(&seat(id)));
        }
        game.tick(end);
        for id in ["a", "b"] {
            assert!(!game.can_resume(&seat(id)));
            game.release(&seat(id), Release::Expired);
        }
        assert!(game.sessions().is_empty());
    }

    #[test]
    fn leaving_preserves_the_other_seat_until_release() {
        let mut game = Vault::default();
        let mut table = picking();
        let room = table.room.clone();
        let original = Instant::now() + Duration::from_secs(100);
        table.stage = Stage::Setup;
        table.waiting_until = Some(original);
        game.rooms.insert(room.clone(), table);
        game.release(&seat("b"), Release::Cancelled);
        let table = game.rooms.get_mut(&room).unwrap();
        assert_eq!(table.until, original);
        assert_eq!(table.sides.len(), 1);
        table.sides.push(Side::new(&seat("b")));
        table.stage = Stage::Playing;
        game.suspend(&seat("b"));
        game.release(&seat("a"), Release::Left);
        assert_eq!(game.rooms[&room].view(1)["result"], "left");
        game.release(&seat("b"), Release::Left);
        assert!(game.rooms.is_empty());
    }
}
