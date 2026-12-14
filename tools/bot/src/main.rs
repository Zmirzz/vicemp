//! `vicemp-bot`: simulated clients for load and soak tests. It runs the real client session
//! over the real secure channel (`vicemp-client-core`'s `SecureSession`) over UDP against the
//! **mock** game, so it proves the server and protocol, never the game integration.
//!
//! ```text
//! vicemp-bot --server 127.0.0.1:7788 [--name bot] [--count 1] [--password PW]
//!            [--build b99f876b74d4a77f] [--radius 20] [--speed 5] [--seconds 0]
//!            [--chat SECS] [--fight SECS] [--churn SECS] [--quiet] [--server-key HEX]
//! ```
//! - `--count N` runs N bots in one process (names `bot1..botN`); `--seconds 0` runs until
//!   stopped (Ctrl+C sends every bot's Bye first).
//! - `--chat S`: each bot says a line every S seconds (exercises `[chat]` and its rate limit).
//! - `--fight S`: each bot's game reports a 10-point hit on another player it sees every S
//!   seconds (exercises `[combat]`; the mock game's health follows the server's damage).
//! - `--churn S`: every S seconds one bot quits and a fresh one joins under its name.
//! - `--quiet`: no per-bot status lines, only the summary.
//!
//! At the end it prints a summary. The exit code is 0 when every bot that ever started joined,
//! 1 otherwise (e.g. all refused), so a script can use it as a smoke test.
//!
//! `--server-key` pins the server's public key (the `server key` line of its startup log); without
//! it a bot takes any key and prints the one it saw. Bots remember nothing.

use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use vicemp_client_core::{ClientConfig, Phase, SecureSession};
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
    chat: f64,
    fight: f64,
    churn: f64,
    quiet: bool,
    server_key: Option<[u8; 32]>,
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
        chat: 0.0,
        fight: 0.0,
        churn: 0.0,
        quiet: false,
        server_key: None,
    };
    let secs = |k: &str, v: String| -> Result<f64, String> {
        v.parse::<f64>().ok().filter(|s| s.is_finite() && *s >= 0.0).ok_or(format!("{k}: seconds, 0 or more"))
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
            "--chat" => a.chat = secs(&k, v()?)?,
            "--fight" => a.fight = secs(&k, v()?)?,
            "--churn" => a.churn = secs(&k, v()?)?,
            "--quiet" => a.quiet = true,
            "--server-key" => a.server_key = Some(vicemp_secure::parse_key_hex(&v()?).ok_or("--server-key: 64 hex digits")?),
            "--help" | "-h" => {
                println!("see the comment at the top of tools/bot/src/main.rs");
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if a.count == 0 {
        return Err("--count must be at least 1".into());
    }
    Ok(a)
}

struct Bot {
    socket: UdpSocket,
    session: SecureSession,
    game: MockGame,
    name: String,
    last_report: Instant,
    joined: bool,
    next_chat_s: f64,
    next_hit_s: f64,
    lines: u64,
}

/// Totals for the summary, including bots that were churned out.
#[derive(Default)]
struct Totals {
    started: u64,
    joined: u64,
    chat_sent: u64,
    chat_seen: u64,
    hits_sent: u64,
    damage_taken: u64,
    datagrams_out: u64,
    datagrams_in: u64,
}

fn new_bot(args: &Args, index: usize, name: String, now_s: f64) -> Bot {
    let socket = UdpSocket::bind(if args.server.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).expect("bind");
    socket.set_nonblocking(true).expect("nonblocking");
    let mut cfg = ClientConfig::new(&name);
    cfg.password = args.password.clone();
    cfg.game_build = args.build;
    let angle = index as f64 * 0.7;
    let path = Path::Circle { center: [angle.cos() * 50.0, angle.sin() * 50.0, 0.0], radius: args.radius, speed: args.speed };
    // Spread periodic actions so bots do not all act in the same tick.
    let stagger = (index as f64 * 0.37) % 1.0;
    Bot {
        socket,
        session: SecureSession::new(cfg, args.server_key),
        game: MockGame::new(path),
        name,
        last_report: Instant::now(),
        joined: false,
        next_chat_s: now_s + args.chat * (1.0 + stagger),
        next_hit_s: now_s + args.fight * (1.0 + stagger),
        lines: 0,
    }
}

fn say_bye(b: &mut Bot, to: SocketAddr, t: &mut Totals) {
    if let Some(bye) = b.session.bye() {
        let _ = b.socket.send_to(&bye, to);
    }
    t.hits_sent += b.session.combat.hits_sent as u64;
    t.damage_taken += b.session.combat.damage_taken as u64;
}

fn main() {
    let args = match parse() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("vicemp-bot: {e}");
            std::process::exit(2);
        }
    };
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    if let Err(e) = ctrlc::set_handler(move || {
        if flag.swap(true, Ordering::SeqCst) {
            std::process::exit(130);
        }
    }) {
        eprintln!("vicemp-bot: no Ctrl+C handler: {e}");
    }

    let name_of = |i: usize| if args.count == 1 { args.name.clone() } else { format!("{}{}", args.name, i + 1) };
    let mut totals = Totals::default();
    let mut bots: Vec<Bot> = (0..args.count).map(|i| new_bot(&args, i, name_of(i), 0.0)).collect();
    totals.started = bots.len() as u64;

    let epoch = Instant::now();
    let mut next_churn_s = args.churn;
    let mut churn_turn = 0usize;
    let mut buf = [0u8; 2048];
    loop {
        let now = epoch.elapsed();
        if stop.load(Ordering::SeqCst) || (args.seconds > 0 && now.as_secs() >= args.seconds) {
            break;
        }
        let (now_us, now_s) = (now.as_micros() as u64, now.as_secs_f64());

        if args.churn > 0.0 && now_s >= next_churn_s {
            next_churn_s += args.churn;
            let i = churn_turn % bots.len();
            churn_turn += 1;
            say_bye(&mut bots[i], args.server, &mut totals);
            if !args.quiet {
                println!("[{}] churn: leaving and joining again", bots[i].name);
            }
            bots[i] = new_bot(&args, i, name_of(i), now_s);
            totals.started += 1;
        }

        for b in &mut bots {
            while let Ok((n, from)) = b.socket.recv_from(&mut buf) {
                if from == args.server {
                    totals.datagrams_in += 1;
                    b.session.handle(&buf[..n], now_us);
                }
            }
            b.game.time_s = now_s;
            for d in b.session.poll(now_us, &mut b.game) {
                totals.datagrams_out += 1;
                let _ = b.socket.send_to(&d, args.server);
            }
            let joined = matches!(b.session.phase(), Phase::Joined { .. });
            if joined && !b.joined {
                b.joined = true;
                totals.joined += 1;
            }
            if joined && args.chat > 0.0 && now_s >= b.next_chat_s {
                b.next_chat_s = now_s + args.chat;
                b.lines += 1;
                if b.session.say(&format!("{} line {}", b.name, b.lines)) {
                    totals.chat_sent += 1;
                }
            }
            if joined && args.fight > 0.0 && now_s >= b.next_hit_s {
                b.next_hit_s = now_s + args.fight;
                if let Some(&target) = b.game.entities.keys().next() {
                    b.game.hurt(target, 10);
                }
            }
            totals.chat_seen += b.session.take_chat().len() as u64;
            for l in b.session.take_log() {
                if !args.quiet {
                    println!("[{}] {l}", b.name);
                }
            }
            if !args.quiet && b.last_report.elapsed() >= Duration::from_secs(5) {
                b.last_report = Instant::now();
                println!(
                    "[{}] {:?} players={} remote_entities={} spawned_in_game={} health={} rtt_ms={}",
                    b.name,
                    b.session.phase(),
                    b.session.players.len(),
                    b.session.entities.len(),
                    b.game.entities.len(),
                    b.game.vitals.health,
                    b.session.rtt_us().map_or("-".into(), |r| format!("{:.1}", r as f64 / 1000.0))
                );
            }
        }
        if args.churn == 0.0
            && bots.iter().all(|b| matches!(b.session.phase(), Phase::Refused { .. } | Phase::Disconnected { .. }))
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    let rtts: Vec<u64> = bots.iter().filter_map(|b| b.session.rtt_us()).collect();
    let refused: Vec<String> = bots
        .iter()
        .filter_map(|b| match b.session.phase() {
            Phase::Refused { .. } | Phase::Disconnected { .. } => Some(format!("{}: {:?}", b.name, b.session.phase())),
            _ => None,
        })
        .collect();
    for b in &mut bots {
        say_bye(b, args.server, &mut totals);
    }
    println!(
        "summary: {} of {} bots joined; chat sent {} seen {}; hits sent {}, damage taken {}; datagrams out {} in {}; rtt {}",
        totals.joined,
        totals.started,
        totals.chat_sent,
        totals.chat_seen,
        totals.hits_sent,
        totals.damage_taken,
        totals.datagrams_out,
        totals.datagrams_in,
        if rtts.is_empty() {
            "-".into()
        } else {
            let avg = rtts.iter().sum::<u64>() as f64 / rtts.len() as f64 / 1000.0;
            format!("avg {avg:.1} ms, max {:.1} ms", *rtts.iter().max().expect("not empty") as f64 / 1000.0)
        }
    );
    for r in &refused {
        println!("  not joined at the end: {r}");
    }
    std::process::exit(if totals.joined == totals.started { 0 } else { 1 });
}
