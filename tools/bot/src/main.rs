//! `vicemp-bot`: a simulated client for load and soak tests. It runs the real client session
//! (`vicemp-client-core`) over UDP against the **mock** game, so it proves the server and
//! protocol, never the game integration.
//!
//! ```text
//! vicemp-bot --server 127.0.0.1:7788 [--name bot] [--count 1] [--password PW]
//!            [--build b99f876b74d4a77f] [--radius 20] [--speed 5] [--seconds 0]
//! ```
//! `--count N` runs N bots in one process (names `bot1..botN`); `--seconds 0` runs until killed.

use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

use vicemp_client_core::{ClientConfig, ClientSession, Phase};
use vicemp_game_api_mock::{MockGame, Path};

struct Args {
    server: SocketAddr,
    name: String,
    count: usize,
    password: String,
    build: [u8; 8],
    radius: f64,
    speed: f64,
    seconds: u64,
}

fn parse() -> Result<Args, String> {
    let mut a = Args {
        server: "127.0.0.1:7788".parse().expect("literal"),
        name: "bot".into(),
        count: 1,
        password: String::new(),
        build: [0; 8],
        radius: 20.0,
        speed: 5.0,
        seconds: 0,
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let mut v = || it.next().ok_or(format!("{k} needs a value"));
        match k.as_str() {
            "--server" => a.server = v()?.to_socket_addrs().map_err(|e| e.to_string())?.next().ok_or("no address")?,
            "--name" => a.name = v()?,
            "--count" => a.count = v()?.parse().map_err(|_| "--count: a number")?,
            "--password" => a.password = v()?,
            "--build" => a.build = vicemp_protocol::parse_build_id(&v()?).ok_or("--build: 16 hex digits")?,
            "--radius" => a.radius = v()?.parse().map_err(|_| "--radius: a number")?,
            "--speed" => a.speed = v()?.parse().map_err(|_| "--speed: a number")?,
            "--seconds" => a.seconds = v()?.parse().map_err(|_| "--seconds: a number")?,
            "--help" | "-h" => {
                println!("see the comment at the top of tools/bot/src/main.rs");
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(a)
}

struct Bot {
    socket: UdpSocket,
    session: ClientSession,
    game: MockGame,
    name: String,
    last_report: Instant,
}

fn main() {
    let args = match parse() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("vicemp-bot: {e}");
            std::process::exit(2);
        }
    };
    let mut bots: Vec<Bot> = (0..args.count)
        .map(|i| {
            let name = if args.count == 1 { args.name.clone() } else { format!("{}{}", args.name, i + 1) };
            let socket = UdpSocket::bind("0.0.0.0:0").expect("bind");
            socket.set_nonblocking(true).expect("nonblocking");
            let mut cfg = ClientConfig::new(&name);
            cfg.password = args.password.clone();
            cfg.game_build = args.build;
            let angle = i as f64 * 0.7;
            let path =
                Path::Circle { center: [angle.cos() * 50.0, angle.sin() * 50.0, 0.0], radius: args.radius, speed: args.speed };
            Bot { socket, session: ClientSession::new(cfg), game: MockGame::new(path), name, last_report: Instant::now() }
        })
        .collect();

    let epoch = Instant::now();
    let mut buf = [0u8; 2048];
    loop {
        let now = epoch.elapsed();
        if args.seconds > 0 && now.as_secs() >= args.seconds {
            break;
        }
        let now_us = now.as_micros() as u64;
        for b in &mut bots {
            while let Ok((n, from)) = b.socket.recv_from(&mut buf) {
                if from == args.server {
                    b.session.handle(&buf[..n], now_us);
                }
            }
            b.game.time_s = now.as_secs_f64();
            for d in b.session.poll(now_us, &mut b.game) {
                let _ = b.socket.send_to(&d, args.server);
            }
            for l in b.session.take_log() {
                println!("[{}] {l}", b.name);
            }
            if b.last_report.elapsed() >= Duration::from_secs(5) {
                b.last_report = Instant::now();
                println!(
                    "[{}] {:?} players={} remote_entities={} spawned_in_game={} rtt_ms={}",
                    b.name,
                    b.session.phase(),
                    b.session.players.len(),
                    b.session.entities.len(),
                    b.game.entities.len(),
                    b.session.rtt_us().map_or("-".into(), |r| format!("{:.1}", r as f64 / 1000.0))
                );
            }
        }
        if bots.iter().all(|b| matches!(b.session.phase(), Phase::Refused { .. } | Phase::Disconnected { .. })) {
            std::process::exit(1);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    for b in &bots {
        if let Some(bye) = b.session.bye() {
            let _ = b.socket.send_to(&bye, args.server);
        }
    }
}
