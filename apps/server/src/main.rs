//! `vicemp-server [--config server.toml]`: the headless dedicated server.
//!
//! Needs no game files, GPU or display. One UDP socket, one thread for the simulation and scripts,
//! one reading console commands. Logs go to stderr (`RUST_LOG=debug` for more).

use std::io::BufRead;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use vicemp_scripting::{Limits, ScriptHost};
use vicemp_server::{Config, Server};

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
            "--version" | "-V" => {
                println!("vicemp-server {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "--help" | "-h" => {
                println!("usage: vicemp-server [--config server.toml]");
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

/// Starts the resources `[resources]` lists. One that fails to start is logged and skipped.
fn start_scripts(server: &mut Server, cfg: &Config, base: &Path) {
    let r = &cfg.resources;
    let dir = base.join(&r.dir);
    let mut host = ScriptHost::new(Limits {
        memory_bytes: r.memory_mb as usize * 1024 * 1024,
        call_budget: Duration::from_millis(r.call_budget_ms as u64),
    });
    for name in &r.start {
        match host.load_dir(&dir, name) {
            Ok(()) => tracing::info!(resource = name, "resource started"),
            Err(e) => tracing::error!(resource = name, "resource not started: {e}"),
        }
    }
    server.set_scripts(host, Some(dir));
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

fn run() -> Result<(), String> {
    let (cfg, base) = load_config()?;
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
    start_scripts(&mut server, &cfg, &base);
    let console = console()?;

    let epoch = Instant::now();
    let now_us = || epoch.elapsed().as_micros() as u64;
    let mut next_tick = Instant::now();
    let mut last_metrics = Instant::now();
    let mut buf = [0u8; 2048];
    'run: loop {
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
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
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
                "metrics"
            );
        }
    }
    tracing::info!("shutting down");
    send_all(&socket, server.shutdown());
    Ok(())
}

fn send_all(socket: &UdpSocket, out: vicemp_server::Out) {
    for (to, bytes) in out {
        if let Err(e) = socket.send_to(&bytes, to) {
            tracing::debug!(%to, %e, "send failed");
        }
    }
}
