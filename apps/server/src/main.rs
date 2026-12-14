//! `vicemp-server [--config server.toml]`: the headless dedicated server.
//! `vicemp-server --query host:port`: ask a running server for its name and players, then exit.
//!
//! Needs no game files, GPU or display. One UDP socket, one thread for the simulation and scripts,
//! one reading console commands. Logs go to stderr (`RUST_LOG=debug` for more).

use std::io::BufRead;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use vicemp_scripting::{Limits, ScriptHost, ServerInfo};
use vicemp_server::{Ban, Config, Server};

const METRICS_EVERY: Duration = Duration::from_secs(30);

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_writer(std::io::stderr)
        .init();
    if let Err(e) = run() {
        tracing::error!("{e}");
        std::process::exit(1);
    }
}

fn load_config() -> Result<(Config, PathBuf), String> {
    let mut args = std::env::args().skip(1);
    let mut path = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config" | "-c" => path = Some(args.next().ok_or("--config needs a path")?),
            "--query" | "-q" => {
                let addr = args.next().ok_or("--query needs host:port")?;
                std::process::exit(match query(&addr) {
                    Ok(text) => {
                        println!("{text}");
                        0
                    }
                    Err(e) => {
                        eprintln!("{addr}: {e}");
                        1
                    }
                });
            }
            "--version" | "-V" => {
                println!("vicemp-server {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "--help" | "-h" => {
                println!("usage: vicemp-server [--config server.toml]\n       vicemp-server --query host:port");
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument {other:?} (try --help)")),
        }
    }
    let path = path.unwrap_or_else(|| "server.toml".into());
    let base = Path::new(&path).parent().map(Path::to_path_buf).unwrap_or_default();
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            tracing::info!(path, "config loaded");
            Ok((Config::parse(&text).map_err(|e| format!("{path}: {e}"))?, base))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            tracing::warn!(path, "no config file; using defaults");
            Ok((Config::default(), base))
        }
        Err(e) => Err(format!("{path}: {e}")),
    }
}

/// Sends one Query (three tries, a second apart) and describes the Info that comes back.
fn query(addr: &str) -> Result<String, String> {
    use std::net::ToSocketAddrs;
    use vicemp_protocol::{Message, Packet, decode_info_any_version, format_build_id};
    let to = addr.to_socket_addrs().map_err(|e| e.to_string())?.next().ok_or("no address")?;
    let bind = if to.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
    let socket = UdpSocket::bind(bind).map_err(|e| e.to_string())?;
    socket.set_read_timeout(Some(Duration::from_secs(1))).map_err(|e| e.to_string())?;
    let token = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(1);
    let bytes = Packet::new(Message::Query { token }).encode().map_err(|e| e.to_string())?;
    let mut buf = [0u8; 2048];
    for _ in 0..3 {
        socket.send_to(&bytes, to).map_err(|e| e.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            let Ok((n, from)) = socket.recv_from(&mut buf) else { break };
            let Some((proto, info)) = (from == to).then(|| decode_info_any_version(&buf[..n])).flatten() else { continue };
            if info.token != token {
                continue;
            }
            let [a, b, c] = info.version;
            let mut text = format!(
                "{}\n  ViceMP {a}.{b}.{c}, protocol {proto}\n  players {}/{}{}\n  game build {}",
                info.name,
                info.players,
                info.max_players,
                if info.password { ", password" } else { "" },
                if info.required_build == [0; 8] { "any".into() } else { format_build_id(&info.required_build) },
            );
            for n in &info.names {
                text.push_str(&format!("\n  - {n}"));
            }
            if (info.names.len() as u16) < info.players && !info.names.is_empty() {
                text.push_str(&format!("\n  ({} more)", info.players - info.names.len() as u16));
            }
            return Ok(text);
        }
    }
    Err("no answer (server down, queries off, or a firewall in the way)".into())
}

/// Starts the resources `[resources]` lists. One that fails to start is logged and skipped.
fn start_scripts(server: &mut Server, cfg: &Config, base: &Path) {
    let r = &cfg.resources;
    let dir = base.join(&r.dir);
    let mut host = ScriptHost::new(Limits {
        memory_bytes: r.memory_mb as usize * 1024 * 1024,
        call_budget: Duration::from_millis(r.call_budget_ms as u64),
    })
    .with_store(base.join(&r.data));
    // Also set by `set_scripts`; here so main chunks already see it.
    host.set_server_info(ServerInfo {
        name: cfg.server.name.clone(),
        max_players: cfg.server.max_players,
        tick_rate: cfg.server.tick_rate,
    });
    for name in &r.start {
        match host.load_dir(&dir, name) {
            Ok(()) => tracing::info!(resource = name, "resource started"),
            Err(e) => tracing::error!(resource = name, "resource not started: {e}"),
        }
    }
    server.set_scripts(host, Some(dir));
}

/// The ban file: `[[ban]]` entries with `name`, `address` and `reason`.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct BanFile {
    #[serde(default)]
    ban: Vec<Ban>,
}

fn load_bans(path: &Path) -> Result<Vec<Ban>, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(toml::from_str::<BanFile>(&t).map_err(|e| format!("{}: {e}", path.display()))?.ban),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Writes the ban list through a temporary file, so a crash never leaves half of it.
fn save_bans(path: &Path, bans: &[Ban]) {
    let result = toml::to_string(&BanFile { ban: bans.to_vec() }).map_err(|e| e.to_string()).and_then(|t| {
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, t).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    });
    match result {
        Ok(()) => tracing::info!(path = %path.display(), bans = bans.len(), "ban list saved"),
        Err(e) => tracing::error!(path = %path.display(), "ban list not saved: {e}"),
    }
}

/// Reads console lines on their own thread. End of input (a service, or stdin from /dev/null)
/// leaves the server running.
fn console() -> Result<Receiver<String>, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("console".into())
        .spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { return };
                if tx.send(line).is_err() {
                    return;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(rx)
}

/// Ctrl+C (and SIGTERM on Linux) asks for the same clean shutdown as `quit`: players get Bye, the
/// script store and ban list are saved. A second one ends the process at once.
fn stop_signal() -> Result<Arc<AtomicBool>, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    ctrlc::set_handler(move || {
        if flag.swap(true, Ordering::SeqCst) {
            eprintln!("stopping now");
            std::process::exit(130);
        }
        eprintln!("stopping (press Ctrl+C again to stop at once)");
    })
    .map_err(|e| format!("stop signal: {e}"))?;
    Ok(stop)
}

fn run() -> Result<(), String> {
    let (cfg, base) = load_config()?;
    let stop = stop_signal()?;
    let socket = UdpSocket::bind(cfg.server.bind).map_err(|e| format!("bind {}: {e}", cfg.server.bind))?;
    let tick = Duration::from_secs(1) / cfg.server.tick_rate as u32;
    tracing::info!(
        name = cfg.server.name,
        bind = %socket.local_addr().map_err(|e| e.to_string())?,
        max_players = cfg.server.max_players,
        protocol = vicemp_protocol::PROTOCOL_VERSION,
        required_build = cfg.game.required_build,
        "vicemp-server {} running",
        env!("CARGO_PKG_VERSION")
    );
    let mut server = Server::new(cfg.clone())?;
    let bans_path = base.join(&cfg.server.bans);
    // A ban file that does not read is an error: starting without it would let banned players in.
    server.set_bans(load_bans(&bans_path)?);
    if !server.bans().is_empty() {
        tracing::info!(bans = server.bans().len(), "ban list loaded");
    }
    start_scripts(&mut server, &cfg, &base);
    let console = console()?;

    let epoch = Instant::now();
    let now_us = || epoch.elapsed().as_micros() as u64;
    let mut next_tick = Instant::now();
    let mut last_metrics = Instant::now();
    let mut buf = [0u8; 2048];
    'run: loop {
        if stop.load(Ordering::SeqCst) {
            break 'run;
        }
        // A closed console (no stdin) ends the loop like an empty one; the server runs on.
        while let Ok(line) = console.try_recv() {
            match line.trim() {
                "quit" | "exit" => break 'run,
                "" => {}
                line => {
                    let (out, say) = server.console(line, now_us());
                    send_all(&socket, out);
                    for l in say {
                        println!("{l}");
                    }
                }
            }
        }
        let wait = next_tick.saturating_duration_since(Instant::now()).max(Duration::from_millis(1));
        socket.set_read_timeout(Some(wait)).map_err(|e| e.to_string())?;
        match socket.recv_from(&mut buf) {
            Ok((n, from)) => send_all(&socket, server.handle(from, &buf[..n], now_us())),
            // Interrupted: a signal (Ctrl+C, SIGTERM) arrived during the wait on Linux; the stop
            // flag is checked at the top of the loop.
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted
                ) => {}
            // Windows reports an ICMP port-unreachable from an earlier send as a recv error.
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
            Err(e) => return Err(format!("recv: {e}")),
        }
        if Instant::now() >= next_tick {
            next_tick += tick;
            if Instant::now() > next_tick + tick * 5 {
                tracing::warn!("server tick fell behind; skipping ahead");
                next_tick = Instant::now() + tick;
            }
            send_all(&socket, server.tick(now_us()));
        }
        if server.take_bans_changed() {
            save_bans(&bans_path, server.bans());
        }
        if last_metrics.elapsed() >= METRICS_EVERY {
            last_metrics = Instant::now();
            let m = server.metrics;
            tracing::info!(
                players = server.player_count(),
                entities = server.registry().len(),
                packets_in = m.packets_in,
                packets_out = m.packets_out,
                kib_in = m.bytes_in / 1024,
                kib_out = m.bytes_out / 1024,
                malformed = m.malformed,
                rate_limited = m.rate_limited,
                rejected_updates = m.rejected_updates,
                hits = m.hits_forwarded,
                hits_rejected = m.hits_rejected,
                deaths = m.deaths,
                chat = m.chat_lines,
                queries = m.queries,
                "metrics"
            );
        }
    }
    tracing::info!("shutting down");
    send_all(&socket, server.shutdown());
    if server.take_bans_changed() {
        save_bans(&bans_path, server.bans());
    }
    Ok(())
}

fn send_all(socket: &UdpSocket, out: vicemp_server::Out) {
    for (to, bytes) in out {
        if let Err(e) = socket.send_to(&bytes, to) {
            tracing::debug!(%to, %e, "send failed");
        }
    }
}
