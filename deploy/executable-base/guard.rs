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
