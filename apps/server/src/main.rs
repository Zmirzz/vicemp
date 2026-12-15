//! `vicemp-server [--config server.toml]`: the headless dedicated server.
//! `vicemp-server --query host:port`: ask a running server for its name and players, then exit.
//!
//! Needs no game files, GPU or display. One UDP socket, one thread for the simulation and scripts,
//! one reading console commands. Logs go to stderr (`RUST_LOG=debug` for more) and, with
//! `[server] log_file`, are appended to that file too.
//!
//! Every datagram goes through the secure channel ([`ServerEndpoint`]) before and after the
//! plaintext server core; the channel's key is read from (or made in) `[server] key`.

use std::io::BufRead;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use vicemp_scripting::{Limits, ScriptHost, ServerInfo};
use vicemp_secure::{ServerEndpoint, ServerKey, key_hex};
use vicemp_server::{Ban, Config, Server, TickStats};

const METRICS_EVERY: Duration = Duration::from_secs(30);

fn main() {
    // The config names the log file, so it is read before logging starts; what reading it has
    // to say is logged once logging runs.
    let loaded = load_config();
    let log_file = match &loaded {
        Ok((cfg, base, _)) if !cfg.server.log_file.is_empty() => Some(base.join(&cfg.server.log_file)),
        _ => None,
    };
    let log_error = init_logging(log_file.as_deref()).err();
    let result = loaded.and_then(|(cfg, base, note)| {
        tracing::info!("{note}");
        if let Some(e) = log_error {
            // Not fatal for the server, but the operator asked for a file: say so loudly.
            tracing::error!("log file not opened, logging to stderr only: {e}");
        }
        run(cfg, base)
    });
    if let Err(e) = result {
        tracing::error!("{e}");
        std::process::exit(1);
    }
}

/// Logs to stderr and, when `file` is given, appends the same lines (without colours) to it,
/// creating its folder. The path comes from `[server] log_file`, checked to stay inside the
/// server folder.
fn init_logging(file: Option<&Path>) -> Result<(), String> {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    let filter = || tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    let stderr = tracing_subscriber::fmt::layer().with_writer(std::io::stderr);
    let opened = file.map(|path| {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::OpenOptions::new().create(true).append(true).open(path).map_err(|e| format!("{}: {e}", path.display()))
    });
    let (file_layer, error) = match opened {
        Some(Ok(f)) => (Some(tracing_subscriber::fmt::layer().with_ansi(false).with_writer(std::sync::Mutex::new(f))), None),
        Some(Err(e)) => (None, Some(e)),
        None => (None, None),
    };
    tracing_subscriber::registry().with(filter()).with(stderr).with(file_layer).init();
    error.map_or(Ok(()), Err)
}

/// The config, the folder paths in it are relative to, and a line to log about where it came from.
fn load_config() -> Result<(Config, PathBuf, String), String> {
    let mut args = std::env::args().skip(1);
    let mut path = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config" | "-c" => path = Some(args.next().ok_or("--config needs a path")?),
            "--query" | "-q" | "--query-json" | "--discover-lan" => {
                let lan = a == "--discover-lan";
                let addr = if lan { "255.255.255.255:7788".into() } else { args.next().ok_or("--query needs host:port")? };
                std::process::exit(match query(&addr, a == "--query-json" || lan, lan) {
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
                println!(
                    "usage: vicemp-server [--config server.toml]\n       vicemp-server --query host:port | --query-json host:port | --discover-lan"
                );
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument {other:?} (try --help)")),
        }
    }
    let path = path.unwrap_or_else(|| "server.toml".into());
    let base = Path::new(&path).parent().map(Path::to_path_buf).unwrap_or_default();
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok((Config::parse(&text).map_err(|e| format!("{path}: {e}"))?, base, format!("config loaded from {path}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok((Config::default(), base, format!("no config file at {path}; using defaults")))
        }
        Err(e) => Err(format!("{path}: {e}")),
    }
}

/// Sends one Query (three tries, a second apart) and describes the Info that comes back.
fn query(addr: &str, json: bool, lan: bool) -> Result<String, String> {
    use std::net::ToSocketAddrs;
    use vicemp_protocol::{Message, Packet, decode_info_any_version, format_build_id};
    let to = addr.to_socket_addrs().map_err(|e| e.to_string())?.next().ok_or("no address")?;
    let bind = if to.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
    let socket = UdpSocket::bind(bind).map_err(|e| e.to_string())?;
    socket.set_broadcast(lan).map_err(|e| e.to_string())?;
    let mut found = std::collections::BTreeMap::new();
    let token = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(1);
    let bytes = Packet::new(Message::Query { token }).encode().map_err(|e| e.to_string())?;
    let mut buf = [0u8; 2048];
    for _ in 0..if lan { 1 } else { 3 } {
        let sent = Instant::now();
        socket.send_to(&bytes, to).map_err(|e| e.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(1);
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            socket.set_read_timeout(Some(left.max(Duration::from_millis(1)))).map_err(|e| e.to_string())?;
            let Ok((n, from)) = socket.recv_from(&mut buf) else { break };
            if from != to && !(lan && from.port() == to.port()) {
                continue;
            }
            let Some((proto, info)) = decode_info_any_version(&buf[..n]) else { continue };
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
            if json {
                let status = serde_json::json!({
                    "address": from.to_string(), "name": info.name, "details": text,
                    "players": info.players, "capacity": info.max_players, "locked": info.password,
                    "protocol_match": proto == vicemp_protocol::PROTOCOL_VERSION,
                    "build": format_build_id(&info.required_build),
                    "rtt_ms": sent.elapsed().as_millis()
                });
                if !lan {
                    return Ok(status.to_string());
                }
                found.insert(from, status);
                if found.len() == 64 {
                    break;
                }
                continue;
            }
            return Ok(text);
        }
    }
    if lan {
        return Ok(serde_json::Value::Array(found.into_values().collect()).to_string());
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
    save_toml(path, &BanFile { ban: bans.to_vec() }, "ban list", bans.len());
}

/// The allowlist file: `names = ["Alice", "Bob"]`.
#[derive(serde::Serialize, serde::Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct AllowFile {
    #[serde(default)]
    names: Vec<String>,
}

/// A missing file is an empty list (nobody may join until names are added); one that does not
/// read or holds an invalid name is an error.
fn load_allowlist(path: &Path) -> Result<Vec<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(toml::from_str::<AllowFile>(&t).map_err(|e| format!("{}: {e}", path.display()))?.names),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            tracing::warn!(path = %path.display(), "no allowlist file: nobody may join until names are added (console: allow <name>)");
            Ok(Vec::new())
        }
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn save_allowlist(path: &Path, names: &[String]) {
    save_toml(path, &AllowFile { names: names.to_vec() }, "allowlist", names.len());
}

/// Writes `value` through a temporary file next to `path`, then renames it over `path`, so a
/// crash never leaves half a file.
fn save_toml<T: serde::Serialize>(path: &Path, value: &T, what: &str, entries: usize) {
    let result = toml::to_string(value).map_err(|e| e.to_string()).and_then(|t| {
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, t).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    });
    match result {
        Ok(()) => tracing::info!(path = %path.display(), entries, "{what} saved"),
        Err(e) => tracing::error!(path = %path.display(), "{what} not saved: {e}"),
    }
}

/// Tick durations over the current metrics window.
#[derive(Default)]
struct TickTimes {
    count: u64,
    total_us: u64,
    max_us: u64,
}

impl TickTimes {
    fn add(&mut self, took: Duration) {
        let us = took.as_micros() as u64;
        self.count += 1;
        self.total_us += us;
        self.max_us = self.max_us.max(us);
    }

    fn take(&mut self) -> TickStats {
        let t = std::mem::take(self);
        TickStats { ticks: t.count, mean_us: t.total_us.checked_div(t.count).unwrap_or(0), max_us: t.max_us }
    }
}

/// Reads the server's secret key, or makes one and writes it when the file does not exist yet.
/// A file that exists but does not read is an error: a silently new key would make every client
/// that remembered the old one refuse to join.
fn load_or_create_key(path: &Path) -> Result<ServerKey, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => ServerKey::from_file_text(&text).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let key = ServerKey::generate()?;
            write_new_secret(path, &key.to_file_text()).map_err(|e| format!("{}: {e}", path.display()))?;
            tracing::info!(path = %path.display(), "server key made (keep this file secret and back it up)");
            Ok(key)
        }
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Creates `path` (never replacing a file) readable only by its owner where the OS has modes.
fn write_new_secret(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()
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

fn run(mut cfg: Config, base: PathBuf) -> Result<(), String> {
    // The local launcher passes a one-session password without writing it to TOML.
    if let Some(value) = std::env::var_os("VICEMP_HOST_PASSWORD").filter(|s| !s.is_empty()) {
        cfg.server.password = value.into_string().map_err(|_| "invalid host password encoding")?;
    }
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
    let key = load_or_create_key(&base.join(&cfg.server.key))?;
    tracing::info!(
        key = key_hex(&key.public()),
        "server key (players can pin it: vodka-test.cmd -ServerKey, vicemp-bot --server-key)"
    );
    let mut secure = ServerEndpoint::new(key, cfg.secure_limits());
    let mut server = Server::new(cfg.clone())?;
    let bans_path = base.join(&cfg.server.bans);
    // A ban file that does not read is an error: starting without it would let banned players in.
    server.set_bans(load_bans(&bans_path)?);
    if !server.bans().is_empty() {
        tracing::info!(bans = server.bans().len(), "ban list loaded");
    }
    let allowlist_path = (!cfg.server.allowlist.is_empty()).then(|| base.join(&cfg.server.allowlist));
    if let Some(path) = &allowlist_path {
        // Like the ban file: a broken allowlist stops the server rather than letting anyone in.
        server.set_allowlist(load_allowlist(path)?).map_err(|e| format!("{}: {e}", path.display()))?;
        tracing::info!(path = %path.display(), names = server.allowlist().len(), "allowlist on");
    }
    start_scripts(&mut server, &cfg, &base);
    let console = console()?;

    let epoch = Instant::now();
    let now_us = || epoch.elapsed().as_micros() as u64;
    let mut next_tick = Instant::now();
    let mut last_metrics = Instant::now();
    let mut tick_times = TickTimes::default();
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
                    tracing::info!(target: "console", "> {line}");
                    let (out, say) = server.console(line, now_us());
                    send_all(&socket, secure.seal(out));
                    for l in say {
                        println!("{l}");
                    }
                }
            }
        }
        let wait = next_tick.saturating_duration_since(Instant::now()).max(Duration::from_millis(1));
        socket.set_read_timeout(Some(wait)).map_err(|e| e.to_string())?;
        match socket.recv_from(&mut buf) {
            Ok((n, from)) => {
                let now = now_us();
                let out = secure.receive(from, &buf[..n], now, |plain| server.handle(from, plain, now));
                send_all(&socket, out);
            }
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
            let now = now_us();
            let started = Instant::now();
            let out = server.tick(now);
            tick_times.add(started.elapsed());
            send_all(&socket, secure.seal(out));
            secure.expire(now);
        }
        if server.take_bans_changed() {
            save_bans(&bans_path, server.bans());
        }
        if let (true, Some(path)) = (server.take_allowlist_changed(), &allowlist_path) {
            save_allowlist(path, server.allowlist());
        }
        if last_metrics.elapsed() >= METRICS_EVERY {
            last_metrics = Instant::now();
            let ticks = tick_times.take();
            let rates = server.end_metrics_window(now_us(), ticks);
            let m = server.metrics;
            let sm = secure.metrics;
            let (sessions, handshaking) = secure.session_counts();
            tracing::info!(
                players = server.player_count(),
                packets_in_per_s = rates.packets_in.round() as u64,
                packets_out_per_s = rates.packets_out.round() as u64,
                kib_in_per_s = format_args!("{:.1}", rates.bytes_in / 1024.0),
                kib_out_per_s = format_args!("{:.1}", rates.bytes_out / 1024.0),
                tick_mean_us = ticks.mean_us,
                tick_max_us = ticks.max_us,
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
                hits_rate_limited = m.hits_rate_limited,
                rapid_health_gains = m.rapid_health_gains,
                deaths = m.deaths,
                chat = m.chat_lines,
                queries = m.queries,
                sessions,
                handshaking,
                handshakes = sm.handshakes,
                handshakes_limited = sm.handshakes_limited,
                sealed_rejected = sm.rejected,
                replayed = sm.replayed,
                "metrics"
            );
        }
    }
    tracing::info!("shutting down");
    send_all(&socket, secure.seal(server.shutdown()));
    if server.take_bans_changed() {
        save_bans(&bans_path, server.bans());
    }
    if let (true, Some(path)) = (server.take_allowlist_changed(), &allowlist_path) {
        save_allowlist(path, server.allowlist());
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

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vicemp-server-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_allowlist_file_round_trips_and_a_broken_one_is_an_error() {
        let dir = temp_dir("allowlist");
        let path = dir.join("allowlist.toml");
        assert_eq!(load_allowlist(&path), Ok(Vec::new()), "a missing file is an empty list");
        save_allowlist(&path, &["Alice".into(), "Bob V".into()]);
        assert_eq!(load_allowlist(&path).unwrap(), ["Alice", "Bob V"]);
        assert!(!path.with_extension("toml.tmp").exists(), "the temporary file was renamed over");
        std::fs::write(&path, "names = [\"Alice\"\n").unwrap();
        assert!(load_allowlist(&path).is_err(), "a broken file stops startup");
        std::fs::write(&path, "name = [\"Alice\"]\n").unwrap();
        assert!(load_allowlist(&path).is_err(), "unknown keys are refused");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tick_times_average_and_reset() {
        let mut t = TickTimes::default();
        assert_eq!(t.take(), TickStats::default());
        t.add(Duration::from_micros(100));
        t.add(Duration::from_micros(300));
        assert_eq!(t.take(), TickStats { ticks: 2, mean_us: 200, max_us: 300 });
        assert_eq!(t.take(), TickStats::default(), "each window starts empty");
    }
}
