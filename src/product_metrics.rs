//! Installation-wide activity counters for the host textfile collector.
//! Labels are fixed enums. No account, game, session, or address is recorded.

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

pub const FILE_NAME: &str = "activity.prom";

const GAME_PHASES: [&str; 5] = ["sleeping", "starting", "ready", "stopping", "failed"];

#[derive(Clone, Copy)]
pub enum SessionKind {
    Peer,
    Dedicated,
}

pub struct Snapshot {
    pub sessions_peer: u64,
    pub sessions_dedicated: u64,
    pub games: [u64; 5],
    pub voice_configured: u64,
    pub voice_rooms: u64,
    pub voice_participants: u64,
    pub websockets_peerjs: u64,
    pub websockets_dedicated: u64,
    pub presence_online: Option<u64>,
}

struct Counter {
    ok: Arc<AtomicU64>,
    err: Arc<AtomicU64>,
}

impl Counter {
    fn new() -> Self {
        Self {
            ok: Arc::new(AtomicU64::new(0)),
            err: Arc::new(AtomicU64::new(0)),
        }
    }

    fn pair(&self) -> (u64, u64) {
        (
            self.ok.load(Ordering::Relaxed),
            self.err.load(Ordering::Relaxed),
        )
    }
}

pub struct Metrics {
    session_starts: [AtomicU64; 2],
    session_failures: [Counter; 2],
    auth: Counter,
    upload: Counter,
    publish: Counter,
    cloud_slot: Counter,
    cloud_checkpoint: Counter,
    house: Counter,
    chat: Counter,
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

impl Metrics {
    pub fn new() -> Self {
        Self {
            session_starts: [AtomicU64::new(0), AtomicU64::new(0)],
            session_failures: [Counter::new(), Counter::new()],
            auth: Counter::new(),
            upload: Counter::new(),
            publish: Counter::new(),
            cloud_slot: Counter::new(),
            cloud_checkpoint: Counter::new(),
            house: Counter::new(),
            chat: Counter::new(),
        }
    }

    pub fn auth(&self, ok: bool) {
        let counter = if ok { &self.auth.ok } else { &self.auth.err };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    pub fn session_started(&self, kind: SessionKind, count: u64) {
        if count > 0 {
            self.session_starts[kind as usize].fetch_add(count, Ordering::Relaxed);
        }
    }

    /// Counts a dropped attempt as a failure. [`Attempt::succeed`] records success
    /// and [`Attempt::disarm`] records neither, for an expected refusal.
    pub fn begin(&self, kind: AttemptKind) -> Attempt {
        let counter = match kind {
            AttemptKind::Session(session) => &self.session_failures[session as usize],
            AttemptKind::Upload => &self.upload,
            AttemptKind::Publish => &self.publish,
            AttemptKind::CloudSlot => &self.cloud_slot,
            AttemptKind::CloudCheckpoint => &self.cloud_checkpoint,
            AttemptKind::HouseCall => &self.house,
            AttemptKind::Chat => &self.chat,
        };
        Attempt {
            ok: Arc::clone(&counter.ok),
            err: Arc::clone(&counter.err),
            count_success: !matches!(kind, AttemptKind::Session(_)),
            armed: true,
        }
    }

    pub fn render(&self, snapshot: &Snapshot) -> String {
        let mut out = String::new();
        out.push_str("# TYPE infuser_sessions_active gauge\n");
        out.push_str(&format!(
            "infuser_sessions_active{{kind=\"peer\"}} {}\ninfuser_sessions_active{{kind=\"dedicated\"}} {}\n",
            snapshot.sessions_peer, snapshot.sessions_dedicated
        ));
        out.push_str("# TYPE infuser_session_starts_total counter\n");
        out.push_str(&format!(
            "infuser_session_starts_total{{kind=\"peer\"}} {}\ninfuser_session_starts_total{{kind=\"dedicated\"}} {}\n",
            self.session_starts[0].load(Ordering::Relaxed),
            self.session_starts[1].load(Ordering::Relaxed)
        ));
        let (peer_fail, dedicated_fail) = (
            self.session_failures[0].pair().1,
            self.session_failures[1].pair().1,
        );
        out.push_str("# TYPE infuser_session_failures_total counter\n");
        out.push_str(&format!(
            "infuser_session_failures_total{{kind=\"peer\"}} {peer_fail}\ninfuser_session_failures_total{{kind=\"dedicated\"}} {dedicated_fail}\n"
        ));
        out.push_str("# TYPE infuser_game_servers gauge\n");
        for (phase, value) in GAME_PHASES.iter().zip(snapshot.games) {
            out.push_str(&format!(
                "infuser_game_servers{{phase=\"{phase}\"}} {value}\n"
            ));
        }
        out.push_str("# TYPE infuser_voice_configured gauge\n");
        out.push_str(&format!(
            "infuser_voice_configured {}\n",
            snapshot.voice_configured
        ));
        out.push_str("# TYPE infuser_voice_rooms gauge\n");
        out.push_str(&format!("infuser_voice_rooms {}\n", snapshot.voice_rooms));
        out.push_str("# TYPE infuser_voice_participants gauge\n");
        out.push_str(&format!(
            "infuser_voice_participants {}\n",
            snapshot.voice_participants
        ));
        out.push_str("# TYPE infuser_websocket_connections gauge\n");
        out.push_str(&format!(
            "infuser_websocket_connections{{kind=\"peerjs\"}} {}\ninfuser_websocket_connections{{kind=\"dedicated\"}} {}\n",
            snapshot.websockets_peerjs, snapshot.websockets_dedicated
        ));
        out.push_str("# TYPE infuser_presence_online gauge\n");
        if let Some(online) = snapshot.presence_online {
            out.push_str(&format!("infuser_presence_online {online}\n"));
        }
        write_result(
            &mut out,
            "# TYPE infuser_auth_checks_total counter\n",
            "infuser_auth_checks_total",
            "",
            self.auth.pair(),
        );
        write_result(
            &mut out,
            "# TYPE infuser_chat_messages_total counter\n",
            "infuser_chat_messages_total",
            "",
            self.chat.pair(),
        );
        out.push_str("# TYPE infuser_publish_results_total counter\n");
        write_action(&mut out, "upload", self.upload.pair());
        write_action(&mut out, "publish", self.publish.pair());
        out.push_str("# TYPE infuser_cloud_writes_total counter\n");
        write_kind_result(
            &mut out,
            "infuser_cloud_writes_total",
            "slot",
            self.cloud_slot.pair(),
        );
        write_kind_result(
            &mut out,
            "infuser_cloud_writes_total",
            "checkpoint",
            self.cloud_checkpoint.pair(),
        );
        write_result(
            &mut out,
            "# TYPE infuser_house_calls_total counter\n",
            "infuser_house_calls_total",
            "",
            self.house.pair(),
        );
        out
    }
}

fn write_result(out: &mut String, typed: &str, name: &str, extra: &str, pair: (u64, u64)) {
    out.push_str(typed);
    let comma = if extra.is_empty() { "" } else { "," };
    out.push_str(&format!(
        "{name}{{{extra}{comma}result=\"ok\"}} {}\n{name}{{{extra}{comma}result=\"error\"}} {}\n",
        pair.0, pair.1
    ));
}

fn write_action(out: &mut String, action: &str, pair: (u64, u64)) {
    out.push_str(&format!(
        "infuser_publish_results_total{{action=\"{action}\",result=\"ok\"}} {}\ninfuser_publish_results_total{{action=\"{action}\",result=\"error\"}} {}\n",
        pair.0, pair.1
    ));
}

fn write_kind_result(out: &mut String, name: &str, kind: &str, pair: (u64, u64)) {
    out.push_str(&format!(
        "{name}{{kind=\"{kind}\",result=\"ok\"}} {}\n{name}{{kind=\"{kind}\",result=\"error\"}} {}\n",
        pair.0, pair.1
    ));
}

#[derive(Clone, Copy)]
pub enum AttemptKind {
    Session(SessionKind),
    Upload,
    Publish,
    CloudSlot,
    CloudCheckpoint,
    HouseCall,
    Chat,
}

#[must_use]
pub struct Attempt {
    ok: Arc<AtomicU64>,
    err: Arc<AtomicU64>,
    count_success: bool,
    armed: bool,
}

impl Attempt {
    pub fn succeed(mut self) {
        if self.count_success {
            self.ok.fetch_add(1, Ordering::Relaxed);
        }
        self.armed = false;
    }

    /// An expected refusal, such as a duplicate title, is neither success nor failure.
    pub fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        if self.armed {
            self.err.fetch_add(1, Ordering::Relaxed);
        }
    }
}

pub fn publish(path: &Path, text: &str) {
    finish(path, crate::private_file::replace(path, text.as_bytes()));
}

fn finish(path: &Path, write: anyhow::Result<()>) {
    static WARNED: AtomicBool = AtomicBool::new(false);
    if write.is_err() {
        // A failed replace leaves the previous file in place. Drop it so the
        // collector cannot scrape counters from a dead process.
        let _ = std::fs::remove_file(path);
        if !WARNED.swap(true, Ordering::Relaxed) {
            tracing::warn!("activity metrics were not written");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> Snapshot {
        Snapshot {
            sessions_peer: 2,
            sessions_dedicated: 1,
            games: [0, 1, 3, 0, 0],
            voice_configured: 1,
            voice_rooms: 1,
            voice_participants: 4,
            websockets_peerjs: 2,
            websockets_dedicated: 3,
            presence_online: Some(5),
        }
    }

    #[test]
    fn render_uses_fixed_labels_and_no_identities() {
        let metrics = Metrics::new();
        metrics.session_started(SessionKind::Peer, 1);
        metrics.session_started(SessionKind::Dedicated, 2);
        metrics.auth(true);
        drop(metrics.begin(AttemptKind::Chat));
        metrics.begin(AttemptKind::HouseCall).succeed();
        let text = metrics.render(&snapshot());
        assert!(text.contains("infuser_sessions_active{kind=\"peer\"} 2\n"));
        assert!(text.contains("infuser_sessions_active{kind=\"dedicated\"} 1\n"));
        assert!(text.contains("infuser_session_starts_total{kind=\"peer\"} 1\n"));
        assert!(text.contains("infuser_session_starts_total{kind=\"dedicated\"} 2\n"));
        assert!(text.contains("infuser_game_servers{phase=\"ready\"} 3\n"));
        assert!(text.contains("infuser_game_servers{phase=\"failed\"} 0\n"));
        assert!(text.contains("infuser_voice_participants 4\n"));
        assert!(text.contains("infuser_websocket_connections{kind=\"dedicated\"} 3\n"));
        assert!(text.contains("infuser_presence_online 5\n"));
        assert!(text.contains("infuser_auth_checks_total{result=\"ok\"} 1\n"));
        assert!(text.contains("infuser_chat_messages_total{result=\"error\"} 1\n"));
        assert!(text.contains("infuser_house_calls_total{result=\"ok\"} 1\n"));
        assert!(!text.contains('@'));
        assert!(!text.contains("player"));
        assert!(!text.contains("peer-"));
    }

    #[test]
    fn a_disarmed_attempt_is_not_a_failure_and_presence_can_be_omitted() {
        let metrics = Metrics::new();
        metrics.begin(AttemptKind::Publish).disarm();
        metrics.begin(AttemptKind::Upload).succeed();
        drop(metrics.begin(AttemptKind::Session(SessionKind::Peer)));
        let mut snap = snapshot();
        snap.presence_online = None;
        let text = metrics.render(&snap);
        assert!(
            text.contains("infuser_publish_results_total{action=\"publish\",result=\"error\"} 0\n")
        );
        assert!(
            text.contains("infuser_publish_results_total{action=\"upload\",result=\"ok\"} 1\n")
        );
        assert!(text.contains("infuser_session_failures_total{kind=\"peer\"} 1\n"));
        assert!(
            !text
                .lines()
                .any(|line| line.starts_with("infuser_presence_online "))
        );
        assert!(text.contains("# TYPE infuser_presence_online gauge\n"));
    }

    #[test]
    fn a_failed_write_removes_the_previous_textfile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("activity.prom");
        std::fs::write(&path, b"stale\n").unwrap();
        finish(&path, Err(anyhow::anyhow!("disk")));
        assert!(!path.exists());
    }
}
