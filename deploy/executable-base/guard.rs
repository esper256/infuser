//! Trusted, statically linked entry point and health check for executable v1.
//! No shell, inherited command, publisher-defined probe or diagnostic output.
use std::{
    env, fs,
    io::{Read, Write},
    net::TcpStream,
    os::unix::process::CommandExt,
    process::{Command, ExitCode},
    time::Duration,
};

fn limit(name: &str) -> Option<u64> {
    fs::read_to_string(format!("/sys/fs/cgroup/{name}"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

// The daemon can accept resource flags while silently ignoring them.
// Verify the effective cgroup from the same process before exec.
fn confined(memory_mb: u64, cpu_millis: u64) -> Option<()> {
    let cpu = fs::read_to_string("/sys/fs/cgroup/cpu.max").ok()?;
    let mut fields = cpu.split_whitespace();
    let quota = fields.next()?.parse::<u64>().ok()?;
    let period = fields.next()?.parse::<u64>().ok()?;
    let status = fs::read_to_string("/proc/self/status").ok()?;
    let field = |name: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .map(str::trim)
    };
    let valid = limit("pids.max")? <= 128
        && limit("memory.max")? <= memory_mb.checked_mul(1024 * 1024)?
        && limit("memory.swap.max")? == 0
        && quota.checked_mul(1000)? <= period.checked_mul(cpu_millis)?
        && field("NoNewPrivs:")? == "1"
        && field("CapEff:")? == "0000000000000000"
        && field("Uid:")?.split_whitespace().all(|id| id == "1000")
        && fs::read_to_string("/proc/net/dev")
            .ok()?
            .lines()
            .skip(2)
            .all(|line| line.trim_start().starts_with("lo:"))
        && fs::read_to_string("/proc/mounts")
            .ok()?
            .lines()
            .any(|line| {
                let mut mount = line.split_whitespace();
                mount.nth(1) == Some("/")
                    && mount
                        .nth(1)
                        .is_some_and(|options| options.split(',').any(|o| o == "ro"))
            });
    valid.then_some(())
}

fn probe() -> Option<()> {
    let path = env::var("INFUSER_HEALTH_PATH").ok()?;
    let timeout = Duration::from_secs(2);
    let mut socket = TcpStream::connect_timeout(&([127, 0, 0, 1], 8080).into(), timeout).ok()?;
    socket.set_read_timeout(Some(timeout)).ok()?;
    socket.set_write_timeout(Some(timeout)).ok()?;
    write!(
        socket,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:8080\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    let mut response = [0; 8192];
    let mut used = 0;
    while used < response.len() {
        let n = socket.read(&mut response[used..]).ok()?;
        if n == 0 {
            return None;
        }
        let old = used;
        used += n;
        if response[old.saturating_sub(3)..used]
            .windows(4)
            .any(|w| w == b"\r\n\r\n")
        {
            return (response.starts_with(b"HTTP/1.1 200 ")
                || response.starts_with(b"HTTP/1.0 200 "))
            .then_some(());
        }
    }
    None
}

fn run() -> Option<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [cmd] if cmd == "api" => session_api(),
        [cmd] if cmd == "gameplay" => gameplay(),
        [cmd] if cmd == "probe" => probe(),
        [cmd] if cmd == "check" => confined(64, 250),
        [entry] if entry.starts_with("/app/") => {
            let memory = env::var("INFUSER_MEMORY_MB").ok()?.parse().ok()?;
            let cpu = env::var("INFUSER_CPU_MILLIS").ok()?.parse().ok()?;
            confined(memory, cpu)?;
            let _ = Command::new(entry).exec();
            None
        }
        _ => None,
    }
}

fn main() -> ExitCode {
    if run().is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

// Both bridges run via docker exec, with pipes separate from server logs.
// Neither accepts a destination from the caller.
fn gameplay() -> Option<()> {
    use std::io;
    let mut socket = TcpStream::connect(("127.0.0.1", 8080)).ok()?;
    socket.set_nodelay(true).ok()?;
    let mut write = socket.try_clone().ok()?;
    std::thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut write);
        let _ = write.shutdown(std::net::Shutdown::Both);
    });
    // Avoid line buffering in stdout during quiet turns.
    let mut buf = [0u8; 16384];
    let mut out = io::stdout().lock();
    loop {
        let n = socket.read(&mut buf).ok()?;
        if n == 0 {
            return Some(());
        }
        out.write_all(&buf[..n]).ok()?;
        out.flush().ok()?;
    }
}

// Local HTTP supports one JSON request per connection, with a known length.
// Only method, target, authorization and body cross the process boundary.
fn request(socket: &mut TcpStream) -> Option<Vec<u8>> {
    use std::io::{BufRead, BufReader};
    socket.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    socket
        .set_write_timeout(Some(Duration::from_secs(2)))
        .ok()?;
    let mut reader = BufReader::new(socket);
    let mut headers = Vec::new();
    while !headers.ends_with(b"\r\n\r\n") {
        let remaining = 8192usize.checked_sub(headers.len())?;
        if reader
            .by_ref()
            .take(remaining as u64)
            .read_until(b'\n', &mut headers)
            .ok()?
            == 0
        {
            return None;
        }
    }
    let mut lines = std::str::from_utf8(&headers).ok()?.lines();
    let mut parts = lines.next()?.split(' ');
    let method = parts.next()?;
    let path = parts.next()?;
    let mut auth = None;
    let mut len = None;
    for line in lines.filter(|s| !s.is_empty()) {
        let (k, v) = line.split_once(':')?;
        if k.eq_ignore_ascii_case("authorization") {
            if auth.replace(v.trim()).is_some() {
                return None;
            }
        } else if k.eq_ignore_ascii_case("content-length") {
            if len.replace(v.trim().parse::<usize>().ok()?).is_some() {
                return None;
            }
        } else if k.eq_ignore_ascii_case("transfer-encoding") {
            return None;
        }
    }
    let len = len.unwrap_or(0);
    if len > 131072 {
        return None;
    }
    let mut frame = format!("{method}\n{path}\n{}\n", auth?).into_bytes();
    let start = frame.len();
    frame.resize(start + len, 0);
    reader.read_exact(&mut frame[start..]).ok()?;
    Some(frame)
}

fn session_api() -> Option<()> {
    use std::io;
    let listener = std::net::TcpListener::bind(("127.0.0.1", 7777)).ok()?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    // A coordinator restart closes stdin even if nobody is making API calls.
    std::thread::spawn(move || {
        let mut input = io::stdin().lock();
        loop {
            let mut header = [0u8; 4];
            if input.read_exact(&mut header).is_err() {
                break;
            }
            let len = u32::from_be_bytes(header) as usize;
            if len > 262144 {
                break;
            }
            let mut response = vec![0; len];
            if input.read_exact(&mut response).is_err() || tx.send(response).is_err() {
                break;
            }
        }
        std::process::exit(0);
    });
    let mut out = io::stdout().lock();
    for socket in listener.incoming() {
        let mut socket = socket.ok()?;
        if let Some(frame) = request(&mut socket) {
            out.write_all(&(frame.len() as u32).to_be_bytes()).ok()?;
            out.write_all(&frame).ok()?;
            out.flush().ok()?;
            let response = rx.recv_timeout(Duration::from_secs(5)).ok()?;
            let _ = socket.write_all(&response);
        }
    }
    None
}
