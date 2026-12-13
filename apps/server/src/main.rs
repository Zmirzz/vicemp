//! `vicemp-server [--config server.toml]`: the headless dedicated server.
//!
//! Needs no game files, GPU or display. One UDP socket, one thread for the simulation, one for
//! reading `quit` from the console. Logs go to stderr (`RUST_LOG=debug` for more).

use std::io::BufRead;
use std::net::UdpSocket;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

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

fn load_config() -> Result<Config, String> {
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
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            tracing::info!(path, "config loaded");
            Config::parse(&text).map_err(|e| format!("{path}: {e}"))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            tracing::warn!(path, "no config file; using defaults");
            Ok(Config::default())
        }
        Err(e) => Err(format!("{path}: {e}")),
    }
}

fn run() -> Result<(), String> {
    let cfg = load_config()?;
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
    let mut server = Server::new(cfg)?;

    let quit = Arc::new(AtomicBool::new(false));
    {
        let quit = quit.clone();
        std::thread::Builder::new()
            .name("console".into())
            .spawn(move || {
                // End of input (a service, or stdin from /dev/null) leaves the server running.
                for line in std::io::stdin().lock().lines() {
                    match line.as_deref().map(str::trim) {
                        Ok("quit") | Ok("exit") => {
                            quit.store(true, Ordering::Relaxed);
                            return;
                        }
                        Ok("") => {}
                        Ok(_) => tracing::info!("commands: quit"),
                        Err(_) => return,
                    }
                }
            })
            .map_err(|e| e.to_string())?;
    }

    let epoch = Instant::now();
    let now_us = || epoch.elapsed().as_micros() as u64;
    let mut next_tick = Instant::now();
    let mut last_metrics = Instant::now();
    let mut buf = [0u8; 2048];
    while !quit.load(Ordering::Relaxed) {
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
