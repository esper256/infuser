//! Linux pilot. Godot opens pipe:// paths under /tmp. Only the inherited
//! stdin carries the rendezvous secret. Game output is never protocol data.
use super::{Client, Launch, random};
use anyhow::{Context, Result, bail, ensure};
use reqwest::Method;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{CWD, Mode, OFlags, mkfifoat, open};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{ErrorKind, Read, Write},
    path::PathBuf,
    process::Child,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const LIMIT: usize = 2 * 1024 * 1024;
const MAX_PENDING: usize = 4;
const OPS: &[&str] = &[
    "ready",
    "load",
    "read",
    "commit",
    "resolve",
    "presence",
    "launch_intent",
    "mark",
    "earned",
    "report_earned",
    "report_best",
];

// Visit expiry comes from the authenticated heartbeat. Advisory requests
// cannot extend the lease. A new expiry starts a new sequence.
#[derive(Default)]
struct VisitRequests {
    expiry: u64,
    saved: bool,
    closing: bool,
    id: u64,
    pending: Option<(u64, u64)>,
}
impl VisitRequests {
    fn next(&mut self, expiry: u64, now: u64) -> Option<Value> {
        if expiry != self.expiry {
            *self = Self {
                expiry,
                id: self.id,
                ..Self::default()
            };
        }
        let left = expiry.saturating_mul(1000).saturating_sub(now);
        if self.pending.is_some_and(|(_, end)| end > now) || left == 0 || left > 60000 {
            return None;
        }
        let (kind, budget) = if !self.saved && left > 1500 {
            self.saved = true;
            ("save_now", 3000.min(left - 1000))
        } else if !self.closing && left <= 4000 {
            self.closing = true;
            ("closing", 750.min(left))
        } else {
            return None;
        };
        self.id += 1;
        self.pending = Some((self.id, now + budget));
        Some(
            json!({"op":"request","kind":kind,"reason":"visit","id":self.id,"deadline":now+budget}),
        )
    }
    fn acknowledge(&mut self, id: u64, status: Option<&str>) {
        if matches!(
            status,
            Some("completed" | "declined" | "unsupported" | "failed")
        ) && self.pending.is_some_and(|(current, _)| id == current)
        {
            self.pending = None;
        }
    }
}

pub(super) struct Pipes {
    expiry: Arc<AtomicU64>,
    name: String,
    paths: [tempfile::TempPath; 2],
    rx: File,
    tx: File,
}

fn wait_for(file: &File, events: PollFlags, millis: i64) -> Result<bool> {
    let mut fds = [PollFd::new(file, events)];
    let timeout = Timespec {
        tv_sec: 0,
        tv_nsec: millis * 1_000_000,
    };
    match poll(&mut fds, Some(&timeout)) {
        Ok(n) => Ok(n != 0),
        Err(rustix::io::Errno::INTR) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn fifo(name: &str, suffix: &str, access: OFlags) -> Result<(tempfile::TempPath, File)> {
    // Godot flattens a slash in a pipe name to an underscore.
    let path = PathBuf::from(format!("/tmp/{name}-{suffix}"));
    mkfifoat(CWD, &path, Mode::RUSR | Mode::WUSR)?;
    let path = tempfile::TempPath::try_from_path(path)?;
    let file = open(
        &*path,
        access | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    Ok((path, file.into()))
}

impl Pipes {
    pub(super) fn new() -> Result<Self> {
        let name = format!("infuser-{}", &random()[..32]);
        let (outgoing, rx) = fifo(&name, "out", OFlags::RDONLY)?;
        let (incoming, tx) = fifo(&name, "in", OFlags::RDWR)?;
        Ok(Self {
            name,
            expiry: Arc::default(),
            paths: [outgoing, incoming],
            rx,
            tx,
        })
    }

    pub(super) fn start(
        self,
        child: &mut Child,
        http: Client,
        launch: &Launch,
        namespace: String,
    ) -> Broker {
        let mut input = child.stdin.take().expect("piped SDK input");
        let origin = launch.game_origin.clone();
        let token = launch.token.clone();
        let expiry = self.expiry.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let worker = thread::spawn(move || -> Result<()> {
            let secret = random();
            let name = &self.name;
            writeln!(input, "{name} {secret}")?;
            drop(input);
            self.serve(http, origin, token, namespace, secret, &stopped)
        });
        Broker {
            stop,
            worker,
            expiry,
        }
    }

    fn serve(
        self,
        http: Client,
        origin: String,
        token: String,
        namespace: String,
        secret: String,
        stopped: &AtomicBool,
    ) -> Result<()> {
        let mut visits = VisitRequests::default();
        let mut paths = Some(self.paths);
        let mut rx = self.rx;
        let mut tx = self.tx;
        let mut incoming = Vec::new();
        let mut outgoing = Vec::new();
        let mut sent = 0;
        let mut calls: Vec<Call> = Vec::new();
        let start = Instant::now();
        let mut last_id = 0;
        let mut buf = [0; 65536];
        let mut last_write = Instant::now();
        while !stopped.load(Ordering::Relaxed) {
            ensure!(
                paths.is_none() || start.elapsed() < Duration::from_secs(15),
                "SDK handshake timed out"
            );
            if sent < outgoing.len() {
                match tx.write(&outgoing[sent..]) {
                    Ok(0) => bail!("SDK output closed"),
                    Ok(n) => sent += n,
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        ensure!(
                            last_write.elapsed() < Duration::from_secs(12),
                            "SDK output stalled"
                        );
                        wait_for(&tx, PollFlags::OUT, 100)?;
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                }
                continue;
            }
            last_write = Instant::now();
            sent = 0;
            outgoing.clear();
            if let Some(i) = calls.iter().position(|c| c.job.is_finished()) {
                let call = calls.swap_remove(i);
                let (ended, result) = call
                    .job
                    .join()
                    .map_err(|_| anyhow::anyhow!("SDK worker stopped"))?;
                ensure!(!ended, "Session ended");
                if !call.cancelled {
                    frame(&mut outgoing, &json!({"id":call.id,"result":result}))?;
                }
                continue;
            }
            if paths.is_none() && self.expiry.load(Ordering::Relaxed) > 0 {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_millis() as u64;
                if let Some(message) = visits.next(self.expiry.load(Ordering::Relaxed), now) {
                    frame(&mut outgoing, &message)?;
                    continue;
                }
            }
            // Wake immediately on input or EOF and avoid spinning between SDK calls.
            if !wait_for(&rx, PollFlags::IN, if calls.is_empty() { 250 } else { 5 })? {
                continue;
            }
            match rx.read(&mut buf) {
                Ok(0) => bail!("SDK input closed"),
                Ok(n) => incoming.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    continue;
                }
                Err(e) => return Err(e.into()),
            }
            while let Some(msg) = next_frame(&mut incoming)? {
                if stopped.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let id = msg["id"].as_u64().context("invalid request id")?;
                let op = msg["op"].as_str().context("missing operation")?;
                if let Some(paths) = paths.take() {
                    ensure!(
                        id == 0 && op == "hello" && msg["version"] == 1 && msg["secret"] == secret,
                        "invalid SDK handshake"
                    );
                    for path in paths {
                        path.close()?;
                    }
                    frame(
                        &mut outgoing,
                        &json!({"version":1,"id":0,"namespace":namespace,"ops":OPS,"max_pending":MAX_PENDING}),
                    )?;
                    continue;
                }
                if op == "result" {
                    visits.acknowledge(id, msg["status"].as_str());
                    continue;
                }
                if op == "cancel" {
                    if let Some(call) = calls.iter_mut().find(|c| c.id == id) {
                        // A dispatched write may already have committed.
                        call.cancelled = true;
                    }
                    continue;
                }
                ensure!(
                    id > last_id && id <= 9007199254740991,
                    "invalid SDK sequence"
                );
                last_id = id;
                if calls.len() >= MAX_PENDING {
                    frame(&mut outgoing, &json!({"id":id,"result":unconfirmed()}))?;
                    continue;
                }
                let Some((method, path, body)) = route(op, &msg["args"]) else {
                    frame(
                        &mut outgoing,
                        &json!({"id":id,"result":{"ok":false,"status":422,"error":"Invalid SDK request."}}),
                    )?;
                    continue;
                };
                let mut request = http
                    .request(method, format!("{origin}/_infuser/api/v1{path}"))
                    .bearer_auth(&token)
                    .header("Origin", &origin)
                    .timeout(Duration::from_secs(8));
                if !body.is_null() {
                    request = request.json(&body);
                }
                let job = thread::spawn(move || {
                    answer(request, path == "/context").unwrap_or_else(|_| (false, unconfirmed()))
                });
                calls.push(Call {
                    id,
                    job,
                    cancelled: false,
                });
            }
        }
        Ok(())
    }
}

struct Call {
    id: u64,
    job: JoinHandle<(bool, Value)>,
    cancelled: bool,
}

pub(super) struct Broker {
    expiry: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    worker: JoinHandle<Result<()>>,
}
impl super::ConnectionHealth for Broker {
    fn visit_expiry(&self, seconds: u64) {
        self.expiry.store(seconds, Ordering::Relaxed);
    }
    fn disconnected(&self) -> bool {
        self.worker.is_finished()
    }
}
impl Drop for Broker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn frame(out: &mut Vec<u8>, msg: &Value) -> Result<()> {
    let bytes = serde_json::to_vec(msg)?;
    ensure!(
        bytes.len() <= LIMIT && out.len() + bytes.len() <= LIMIT,
        "SDK response too large"
    );
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend(bytes);
    Ok(())
}

fn next_frame(input: &mut Vec<u8>) -> Result<Option<Value>> {
    if input.len() < 4 {
        return Ok(None);
    }
    let n = u32::from_le_bytes(input[..4].try_into().unwrap()) as usize;
    ensure!((1..=LIMIT).contains(&n), "invalid SDK frame size");
    if input.len() < n + 4 {
        return Ok(None);
    }
    let value = serde_json::from_slice(&input[4..n + 4])?;
    input.drain(..n + 4);
    Ok(Some(value))
}

// Closed operation list. No request can select a host, header or arbitrary path.
fn route(op: &str, a: &Value) -> Option<(Method, String, Value)> {
    let key = |name: &str| {
        a[name].as_str().filter(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        })
    };
    let get = |s: &str| (Method::GET, s.to_owned(), Value::Null);
    Some(match op {
        "ready" => get("/context"),
        "presence" => get("/presence/v1"),
        "launch_intent" => (
            Method::POST,
            "/launch-intent/v1/consume".into(),
            Value::Null,
        ),
        "load" | "read" | "commit" | "resolve" => {
            let path = format!("/cloud/v1/groups/{}", key("group")?);
            match op {
                "load" => get(&path),
                "read" => get(&format!("{path}/revisions/{}", key("revision")?)),
                _ => {
                    let c = &a["checkpoint"];
                    (
                        Method::POST,
                        path,
                        json!({
                            "expected_revision":c.get("expectedRevision")?,
                            "commit_id":c["commitId"],
                            "files":c["files"],
                            "summary":c["summary"].as_str().unwrap_or(""),
                            "resolve_candidate":c.get("candidateRevision").unwrap_or(&c["resolveCandidate"])
                        }),
                    )
                }
            }
        }
        "mark" => (
            Method::PUT,
            format!("/lifecycle/v1/{}", key("phase")?),
            json!({}),
        ),
        "earned" => get("/achievements/v1/earned"),
        "report_earned" => (
            Method::PUT,
            "/achievements/v1/earned".into(),
            json!({"ids":a["ids"],"source":a["source"]}),
        ),
        "report_best" => (
            Method::PUT,
            format!("/bests/v1/{}", key("metric")?),
            json!({"value":a["value"],"source":a["source"],"rules":a["rules"]}),
        ),
        _ => return None,
    })
}

fn unconfirmed() -> Value {
    json!({"ok":false,"status":0,"error":"Could not confirm the request. Keep the same pending save."})
}

fn public_context(raw: &Value) -> Value {
    let mut result = json!({});
    for key in [
        "app_id",
        "deployment_id",
        "build_id",
        "player_id",
        "name",
        "guest",
        "manifest",
        "graphics_resolution",
        "visit",
    ] {
        result[key] = raw[key].clone();
    }
    let caps = &raw["capabilities"];
    let sdk = &caps["sdk"];
    let enabled: Vec<_> = sdk["capabilities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| {
            v.as_str()
                .is_some_and(|name| infuser_native_protocol::PIPE_CAPABILITIES.contains(&name))
        })
        .collect();
    result["capabilities"] = json!({"cloud_checkpoints":caps["cloud_checkpoints"],"sdk":{"capabilities":enabled,"best_rules":sdk["best_rules"]}});
    result
}

fn answer(request: reqwest::blocking::RequestBuilder, context: bool) -> Result<(bool, Value)> {
    let response = request.send()?;
    if response
        .headers()
        .get("Infuser-Session")
        .is_some_and(|v| v == "ended")
    {
        return Ok((true, Value::Null));
    }
    let status = response.status().as_u16();
    let mut bytes = Vec::new();
    response.take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= LIMIT, "response too large");
    let value: Value = serde_json::from_slice(&bytes)?;
    ensure!(value.is_object(), "invalid response");
    let result = if (200..300).contains(&status) || status == 409 && value["status"] == "conflict" {
        let value = if context {
            public_context(&value)
        } else {
            value
        };
        json!({"ok":true,"status":status,"value":value})
    } else {
        let error = &value["error"];
        json!({"ok":false,"status":status,"code":error["code"].as_str().unwrap_or(""),"error":error["message"].as_str().or(error.as_str()).unwrap_or("Request failed.")})
    };
    Ok((false, result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cutoff_requests_are_bounded_and_never_extend_a_visit() {
        let mut requests = VisitRequests::default();
        assert!(requests.next(120, 0).is_none());
        let save = requests.next(120, 117000).unwrap();
        assert_eq!(save["kind"], "save_now");
        assert_eq!(save["deadline"], 119000);
        requests.acknowledge(2, Some("completed"));
        assert!(requests.next(120, 117010).is_none());
        requests.acknowledge(1, Some("failed"));
        assert_eq!(requests.next(120, 117020).unwrap()["kind"], "closing");
        assert!(requests.next(120, 119900).is_none());
        assert!(requests.next(120, 120000).is_none());
        assert_eq!(requests.next(180, 120000).unwrap()["id"], 3);
        assert!(requests.next(180, 130000).is_none());
        assert_eq!(requests.next(180, 179800).unwrap()["deadline"], 180000);
    }

    #[test]
    fn bounded_frames_survive_split_header_and_payload() {
        let mut packet = Vec::new();
        let value = json!({"id":1,"data":"x".repeat(1048576)});
        frame(&mut packet, &value).unwrap();
        frame(&mut packet, &json!({"id":2})).unwrap();
        let mut buf = packet[..2].to_vec();
        assert!(next_frame(&mut buf).unwrap().is_none());
        buf.extend(&packet[2..36]);
        assert!(next_frame(&mut buf).unwrap().is_none());
        buf.extend(&packet[36..]);
        assert_eq!(next_frame(&mut buf).unwrap(), Some(value));
        assert_eq!(next_frame(&mut buf).unwrap().unwrap()["id"], 2);
        assert!(buf.is_empty());
        for n in [0, LIMIT as u32 + 1, u32::MAX] {
            assert!(next_frame(&mut n.to_le_bytes().to_vec()).is_err());
        }
    }

    #[test]
    fn no_generic_proxy_or_heartbeat() {
        for key in ["", "..", "a/b", "%2F", "a?x", "a#b", "https://example.org"] {
            let args = json!({"group":key,"metric":key,"phase":key});
            for op in ["load", "report_best", "mark"] {
                assert!(route(op, &args).is_none());
            }
            assert!(route("read", &json!({"group":"save","revision":key})).is_none());
        }
        for op in ["heartbeat", "fetch", "socket", "join"] {
            assert!(route(op, &json!({})).is_none());
        }
        assert!(route("commit", &json!({"group":"save","checkpoint":{"files":{}}})).is_none());
    }

    #[test]
    fn context_is_an_allow_list() {
        let raw = json!({"guest":false,"player_id":"player","player_ticket":"private","chat_launch":"private","future_field":"private",
            "capabilities":{"sdk":{"capabilities":["identity.v1","peers.rooms.v1"],"internal":"private"},"sessions":"private"}});
        let public = public_context(&raw);
        assert_eq!(public["player_id"], "player");
        assert_eq!(
            public["capabilities"]["sdk"]["capabilities"],
            json!(["identity.v1"])
        );
        assert!(!public.to_string().contains("private"));
    }

    #[test]
    fn handshake_unlinks_both_names_and_closing_the_game_ends_the_broker() {
        let pipes = Pipes::new().unwrap();
        let paths = pipes.paths.each_ref().map(|p| p.to_path_buf());
        let mut writer = File::options().write(true).open(&paths[0]).unwrap();
        let mut reader = File::open(&paths[1]).unwrap();
        let worker = thread::spawn(move || {
            pipes.serve(
                Client::new(),
                String::new(),
                String::new(),
                "Infuser/test".into(),
                "challenge".into(),
                &AtomicBool::new(false),
            )
        });
        let mut packet = Vec::new();
        frame(
            &mut packet,
            &json!({"version":1,"id":0,"op":"hello","secret":"challenge"}),
        )
        .unwrap();
        writer.write_all(&packet).unwrap();
        assert!(wait_for(&reader, PollFlags::IN, 999).unwrap());
        let mut buf = [0; 1024];
        let n = reader.read(&mut buf).unwrap();
        let hello = next_frame(&mut buf[..n].to_vec()).unwrap().unwrap();
        assert_eq!(hello["namespace"], "Infuser/test");
        assert_eq!(hello["ops"], json!(OPS));
        assert!(paths.iter().all(|path| !path.exists()));
        drop(writer);
        assert_eq!(
            worker.join().unwrap().unwrap_err().to_string(),
            "SDK input closed"
        );
    }

    #[test]
    fn wrong_challenge_is_rejected_before_dispatch() {
        let pipes = Pipes::new().unwrap();
        let mut writer = File::options().write(true).open(&*pipes.paths[0]).unwrap();
        let mut packet = Vec::new();
        frame(
            &mut packet,
            &json!({"version":1,"id":0,"op":"hello","secret":"wrong"}),
        )
        .unwrap();
        writer.write_all(&packet).unwrap();
        let result = pipes.serve(
            Client::new(),
            String::new(),
            String::new(),
            "Infuser/test".into(),
            "challenge".into(),
            &AtomicBool::new(false),
        );
        assert_eq!(result.unwrap_err().to_string(), "invalid SDK handshake");
    }

    #[test]
    fn rendezvous_is_private_and_removed_on_failure() {
        use std::os::unix::fs::PermissionsExt;
        let pipes = Pipes::new().unwrap();
        let paths = pipes.paths.each_ref().map(|p| p.to_path_buf());
        for item in &paths {
            assert_eq!(item.metadata().unwrap().permissions().mode() & 0o077, 0);
        }
        drop(pipes);
        assert!(paths.iter().all(|p| !p.exists()));
    }
}
